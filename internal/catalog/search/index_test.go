package search_test

import (
	"context"
	"database/sql"
	"fmt"
	"reflect"
	"sort"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/search"
	"github.com/kownip/moss/internal/platform/db"
	"github.com/kownip/moss/internal/platform/db/dbtest"
)

// These tests run on SQLite, and on Postgres when MOSS_TEST_POSTGRES_DSN is
// set (see dbtest), so both index implementations pass the same contract.

type env struct {
	t     *testing.T
	ctx   context.Context
	db    *sql.DB
	store *catalog.Store
	index *search.Index
}

func newEnv(t *testing.T) *env {
	t.Helper()
	database := dbtest.Open(t)
	idx := search.New(database)
	if _, err := idx.EnsureSchema(context.Background()); err != nil {
		t.Fatal(err)
	}
	store := catalog.NewStore(database)
	store.SetIndexer(idx)
	return &env{t: t, ctx: context.Background(), db: database, store: store, index: idx}
}

// q rebinds a query for e's driver.
func (e *env) q(query string) string { return db.Rebind(e.db, query) }

func (e *env) library(name, kind string) catalog.Library {
	e.t.Helper()
	l := catalog.Library{Name: name, Kind: kind, RootPath: "/media/" + name}
	if err := e.store.CreateLibrary(e.ctx, &l); err != nil {
		e.t.Fatal(err)
	}
	return l
}

// movie creates a matched movie with one live file.
func (e *env) movie(lib catalog.Library, title string, year int, u catalog.MovieUpdate) catalog.Movie {
	e.t.Helper()
	m := e.unmatchedMovie(lib, title, year)
	u.Title, u.Year = title, year
	if u.SortTitle == "" {
		u.SortTitle = strings.ToLower(title)
	}
	if err := e.store.ApplyMovieMetadata(e.ctx, m.ID, u); err != nil {
		e.t.Fatal(err)
	}
	return m
}

func (e *env) unmatchedMovie(lib catalog.Library, title string, year int) catalog.Movie {
	e.t.Helper()
	m := catalog.Movie{LibraryID: lib.ID, Title: title, SortTitle: strings.ToLower(title), Year: year}
	if err := e.store.CreateMovie(e.ctx, &m); err != nil {
		e.t.Fatal(err)
	}
	e.file(lib, catalog.OwnerMovie, m.ID, fmt.Sprintf("%s (%d).mkv", title, year))
	return m
}

func (e *env) file(lib catalog.Library, ownerKind, ownerID, rel string) catalog.VideoFile {
	e.t.Helper()
	f := catalog.VideoFile{OwnerKind: ownerKind, OwnerID: ownerID, LibraryID: lib.ID, RelPath: rel,
		Size: 1, MTime: time.UnixMilli(1), Version: "v1", ProbedAt: time.UnixMilli(2)}
	if err := e.store.SaveVideoFile(e.ctx, &f, nil); err != nil {
		e.t.Fatal(err)
	}
	return f
}

// series creates a matched series with matched episodes, each with a live
// file. eps maps "SxE" order: titles[i] is episode i+1 of season 1.
func (e *env) series(lib catalog.Library, title string, year int, titles ...string) (catalog.Series, []catalog.Episode) {
	e.t.Helper()
	ser := catalog.Series{LibraryID: lib.ID, Title: title, SortTitle: strings.ToLower(title), Year: year}
	if err := e.store.CreateSeries(e.ctx, &ser); err != nil {
		e.t.Fatal(err)
	}
	if err := e.store.ApplySeriesMetadata(e.ctx, ser.ID, catalog.SeriesUpdate{
		Title: title, SortTitle: strings.ToLower(title), Year: year}); err != nil {
		e.t.Fatal(err)
	}
	season := catalog.Season{SeriesID: ser.ID, Number: 1}
	if err := e.store.CreateSeason(e.ctx, &season); err != nil {
		e.t.Fatal(err)
	}
	var eps []catalog.Episode
	for i, et := range titles {
		ep := catalog.Episode{SeasonID: season.ID, SeriesID: ser.ID, Number: i + 1, Title: et}
		if err := e.store.SaveEpisode(e.ctx, &ep); err != nil {
			e.t.Fatal(err)
		}
		if err := e.store.ApplyEpisodeMetadata(e.ctx, ep.ID, catalog.EpisodeUpdate{
			Title: et, AirDate: "2008-01-20"}); err != nil {
			e.t.Fatal(err)
		}
		e.file(lib, catalog.OwnerEpisode, ep.ID, title+"/"+et+".mkv")
		eps = append(eps, ep)
	}
	return ser, eps
}

func (e *env) search(q search.Query) search.Page {
	e.t.Helper()
	if q.Limit == 0 {
		q.Limit = 50
	}
	if !q.Scope.All && q.Scope.Libraries == nil {
		q.Scope.All = true
	}
	page, err := e.index.Search(e.ctx, q)
	if err != nil {
		e.t.Fatalf("Search(%q): %v", q.Text, err)
	}
	return page
}

func titles(p search.Page) []string {
	out := []string{}
	for _, h := range p.Hits {
		out = append(out, h.Title)
	}
	return out
}

func (e *env) wantTitles(q string, want ...string) {
	e.t.Helper()
	if want == nil {
		want = []string{}
	}
	if got := titles(e.search(search.Query{Text: q})); !reflect.DeepEqual(got, want) {
		e.t.Errorf("search %q = %q, want %q", q, got, want)
	}
}

func TestRelevance(t *testing.T) {
	e := newEnv(t)
	films := e.library("Films", catalog.KindMovies)
	shows := e.library("Shows", catalog.KindShows)
	e.library("Bat Cave", catalog.KindMovies)

	e.movie(films, "The Bat Whisperer", 2001, catalog.MovieUpdate{})
	e.movie(films, "Batman", 1989, catalog.MovieUpdate{})
	e.movie(films, "Batman Returns", 1992, catalog.MovieUpdate{})
	e.movie(films, "Combat Zone", 1999, catalog.MovieUpdate{})
	e.movie(films, "Night Watch", 2004, catalog.MovieUpdate{Overview: "A vampire hunter stalks the bat people of Moscow."})
	e.movie(films, "Amélie", 2001, catalog.MovieUpdate{OriginalTitle: "Le Fabuleux Destin d'Amélie Poulain"})
	e.movie(films, "Spider-Man: Far From Home", 2019, catalog.MovieUpdate{})
	e.movie(films, "Ocean's Eleven", 2001, catalog.MovieUpdate{})
	e.movie(films, "Dune", 1984, catalog.MovieUpdate{})
	e.movie(films, "Dune", 2021, catalog.MovieUpdate{})
	e.movie(films, "Dune: Part Two", 2024, catalog.MovieUpdate{})
	e.movie(films, "Breaking Point", 2009, catalog.MovieUpdate{})
	e.movie(films, "1917", 2019, catalog.MovieUpdate{})
	e.series(shows, "Breaking Bad", 2008, "Pilot", "Cat's in the Bag...", "Breaking Point")

	// Title prefix beats word prefix, which beats other fields; libraries last.
	e.wantTitles("bat", "Batman", "Batman Returns", "The Bat Whisperer", "Night Watch", "Bat Cave")
	// No mid-word matches (decision Q11).
	e.wantTitles("atma")
	// Accents fold both ways.
	e.wantTitles("amelie", "Amélie")
	e.wantTitles("AMÉLIE", "Amélie")
	// Hyphenated words also match written together, and apart.
	e.wantTitles("spiderman", "Spider-Man: Far From Home")
	e.wantTitles("spider man", "Spider-Man: Far From Home")
	e.wantTitles("far from", "Spider-Man: Far From Home")
	e.wantTitles("oceans", "Ocean's Eleven")
	e.wantTitles("ocean's 11") // every word must match
	// Exact before prefix; equal titles fall back to sort title then id, a
	// year in the query matches only that title's year field.
	got := titles(e.search(search.Query{Text: "dune"}))
	if want := []string{"Dune", "Dune", "Dune: Part Two"}; !reflect.DeepEqual(got, want) {
		t.Errorf("search dune = %q, want %q", got, want)
	}
	page := e.search(search.Query{Text: "dune 2021"})
	if len(page.Hits) != 1 || page.Hits[0].Year != 2021 {
		t.Errorf("search dune 2021 = %+v, want only the 2021 Dune", page.Hits)
	}
	e.wantTitles("1917", "1917")
	// A movie outranks an episode of the same tier.
	e.wantTitles("breaking point", "Breaking Point", "Breaking Point")
	page = e.search(search.Query{Text: "breaking point"})
	if page.Hits[0].Kind != search.KindMovie || page.Hits[1].Kind != search.KindEpisode {
		t.Errorf("breaking point kinds = %s, %s; want movie, episode", page.Hits[0].Kind, page.Hits[1].Kind)
	}
	// The series title does not leak into its episodes without SxxEyy.
	e.wantTitles("breaking bad", "Breaking Bad")
	// SxxEyy restricts to that episode, and then matches the series title.
	page = e.search(search.Query{Text: "breaking bad s01e02"})
	if len(page.Hits) != 1 || page.Hits[0].Title != "Cat's in the Bag..." ||
		page.Hits[0].Season != 1 || page.Hits[0].Episode != 2 || page.Hits[0].ParentTitle != "Breaking Bad" {
		t.Errorf("breaking bad s01e02 = %+v", page.Hits)
	}
	if page.Hits[0].Matched != search.FieldSeries {
		t.Errorf("s01e02 matched = %q, want series", page.Hits[0].Matched)
	}
	e.wantTitles("S01E01", "Pilot")
	e.wantTitles("s01e09")
	// Query syntax never reaches the engine.
	for _, q := range []string{`"`, `bat"`, `*`, `bat*`, `NEAR(bat)`, `{title}: bat`, `bat OR`, `-bat`, `'`, `a:*B`, `!`, `(`, `\`, `%`, `_`} {
		if _, err := e.index.Search(e.ctx, search.Query{Text: q, Limit: 5, Scope: search.Scope{All: true}}); err != nil {
			t.Errorf("Search(%q): %v", q, err)
		}
	}
	// A one-character query works by prefix.
	if len(e.search(search.Query{Text: "b"}).Hits) == 0 {
		t.Error("search b found nothing")
	}
}

func TestMatchedAndSnippet(t *testing.T) {
	e := newEnv(t)
	films := e.library("Films", catalog.KindMovies)
	e.movie(films, "Night Watch", 2004, catalog.MovieUpdate{Overview: "A vampire hunter stalks the bat people of Moscow."})
	e.movie(films, "Amélie", 2001, catalog.MovieUpdate{OriginalTitle: "Le Fabuleux Destin d'Amélie Poulain"})
	e.movie(films, "Alien", 1979, catalog.MovieUpdate{Genres: []string{"Horror", "Science Fiction"}})

	tests := []struct {
		q, tier, matched string
		snippetMatch     string
	}{
		{"night", "title", search.FieldTitle, ""},
		{"vampire", "other", search.FieldOverview, "vampire"},
		{"fabuleux", "other", search.FieldOriginalTitle, "Fabuleux"},
		{"horror", "other", search.FieldGenres, "Horror"},
	}
	for _, tc := range tests {
		page := e.search(search.Query{Text: tc.q})
		if len(page.Hits) != 1 {
			t.Fatalf("search %q = %d hits", tc.q, len(page.Hits))
		}
		h := page.Hits[0]
		if h.Matched != tc.matched {
			t.Errorf("search %q matched = %q, want %q", tc.q, h.Matched, tc.matched)
		}
		var marked []string
		for _, s := range h.Snippet {
			if s.Match {
				marked = append(marked, s.Text)
			}
		}
		if tc.snippetMatch == "" {
			if h.Snippet != nil {
				t.Errorf("search %q: title match has a snippet %+v", tc.q, h.Snippet)
			}
		} else if !reflect.DeepEqual(marked, []string{tc.snippetMatch}) {
			t.Errorf("search %q snippet marks %q, want [%s] (%+v)", tc.q, marked, tc.snippetMatch, h.Snippet)
		}
	}
}

func TestVisibility(t *testing.T) {
	e := newEnv(t)
	films := e.library("Films", catalog.KindMovies)

	// Unmatched titles stay out of search (decision Q3).
	m := e.unmatchedMovie(films, "Heat", 1995)
	e.wantTitles("heat")
	if err := e.store.SetMatchStatus(e.ctx, m.ID, catalog.MatchManual); err != nil {
		t.Fatal(err)
	}
	e.wantTitles("heat", "Heat")

	// A title with no live file is hidden, and comes back with its file.
	files, err := e.store.ListMovieFiles(e.ctx, m.ID)
	if err != nil || len(files) != 1 {
		t.Fatalf("files = %v, %v", files, err)
	}
	if err := e.store.MarkFileRemoved(e.ctx, files[0].ID, time.Now()); err != nil {
		t.Fatal(err)
	}
	e.wantTitles("heat")
	if err := e.store.MarkFileRestored(e.ctx, files[0].ID); err != nil {
		t.Fatal(err)
	}
	e.wantTitles("heat", "Heat")

	// A metadata refresh is visible at once.
	if err := e.store.ApplyMovieMetadata(e.ctx, m.ID, catalog.MovieUpdate{Title: "Heat (Director's Cut)", SortTitle: "heat", Year: 1995}); err != nil {
		t.Fatal(err)
	}
	e.wantTitles("director", "Heat (Director's Cut)")

	// Purging the removed file deletes the movie and its entry.
	if err := e.store.MarkFileRemoved(e.ctx, files[0].ID, time.UnixMilli(10)); err != nil {
		t.Fatal(err)
	}
	if n, err := e.store.PurgeRemoved(e.ctx, films.ID, time.Now()); err != nil || n != 1 {
		t.Fatalf("PurgeRemoved = %d, %v", n, err)
	}
	var n int
	if err := e.db.QueryRowContext(e.ctx, "SELECT COUNT(*) FROM search_docs WHERE kind = 'movie'").Scan(&n); err != nil {
		t.Fatal(err)
	}
	if n != 0 {
		t.Errorf("movie entries after purge = %d, want 0", n)
	}
}

func TestSeriesTitleReachesEpisodes(t *testing.T) {
	e := newEnv(t)
	shows := e.library("Shows", catalog.KindShows)
	ser, eps := e.series(shows, "Lost", 2004, "Pilot")
	if err := e.store.ApplySeriesMetadata(e.ctx, ser.ID, catalog.SeriesUpdate{Title: "Lost (2004)", SortTitle: "lost"}); err != nil {
		t.Fatal(err)
	}
	page := e.search(search.Query{Text: "pilot"})
	if len(page.Hits) != 1 || page.Hits[0].ParentTitle != "Lost (2004)" || page.Hits[0].ParentID != ser.ID {
		t.Errorf("episode after series rename = %+v", page.Hits)
	}
	if page.Hits[0].ID != eps[0].ID {
		t.Errorf("episode id = %s, want %s", page.Hits[0].ID, eps[0].ID)
	}
	// A series whose only episode loses its file is hidden too.
	files, err := e.store.ListEpisodeFiles(e.ctx, eps[0].ID)
	if err != nil {
		t.Fatal(err)
	}
	if err := e.store.MarkFileRemoved(e.ctx, files[0].ID, time.Now()); err != nil {
		t.Fatal(err)
	}
	e.wantTitles("lost")
}

func TestLibraries(t *testing.T) {
	e := newEnv(t)
	films := e.library("Films", catalog.KindMovies)
	e.movie(films, "Fight Club", 1999, catalog.MovieUpdate{})
	e.wantTitles("fi", "Fight Club", "Films")

	name := "Cinema"
	if _, err := e.store.UpdateLibrary(e.ctx, films.ID, catalog.LibraryPatch{Name: &name}); err != nil {
		t.Fatal(err)
	}
	e.wantTitles("cine", "Cinema")
	page := e.search(search.Query{Text: "fight"})
	if page.Hits[0].LibraryName != "Cinema" {
		t.Errorf("library name = %q, want Cinema", page.Hits[0].LibraryName)
	}

	if _, err := e.store.DeleteLibrary(e.ctx, films.ID); err != nil {
		t.Fatal(err)
	}
	e.wantTitles("fight")
	e.wantTitles("cinema")
}

// TestAccess is the access table test (decision Q27): only libraries in the
// caller's scope produce hits, filters and cursors cannot widen it, and a
// title held by two libraries is found through whichever one is visible.
func TestAccess(t *testing.T) {
	e := newEnv(t)
	kids := e.library("Kids", catalog.KindMovies)
	adults := e.library("Adults", catalog.KindMovies)
	e.movie(kids, "Toy Story", 1995, catalog.MovieUpdate{})
	e.movie(adults, "Toy Soldiers", 1991, catalog.MovieUpdate{})
	e.movie(adults, "Toy Story", 1995, catalog.MovieUpdate{}) // the same title in both libraries
	e.movie(kids, "Toys", 1992, catalog.MovieUpdate{})

	// Order is covered by TestRelevance; equal titles tie on everything
	// but their random ids, so compare sorted.
	byLib := func(p search.Page) []string {
		out := []string{}
		for _, h := range p.Hits {
			out = append(out, h.Title+"@"+h.LibraryName)
		}
		sort.Strings(out)
		return out
	}
	tests := []struct {
		name  string
		scope search.Scope
		lib   string
		kinds []string
		want  []string
	}{
		{"admin", search.Scope{All: true}, "", nil,
			[]string{"Toy Story@Adults", "Toy Story@Kids", "Toy Soldiers@Adults", "Toys@Kids", "Kids@Kids"}},
		{"no grants", search.Scope{Libraries: []string{}}, "", nil, []string{}},
		{"kids only", search.Scope{Libraries: []string{kids.ID}}, "", nil,
			[]string{"Toy Story@Kids", "Toys@Kids", "Kids@Kids"}},
		{"library filter cannot widen", search.Scope{Libraries: []string{kids.ID}}, adults.ID, nil, []string{}},
		{"library filter narrows", search.Scope{All: true}, adults.ID, nil,
			[]string{"Toy Story@Adults", "Toy Soldiers@Adults"}},
		{"unknown library id", search.Scope{All: true}, "nope", nil, []string{}},
		{"kind filter", search.Scope{All: true}, "", []string{search.KindLibrary}, []string{"Kids@Kids"}},
		{"unknown kind", search.Scope{All: true}, "", []string{"setting"}, []string{}},
		{"known and unknown kind", search.Scope{All: true}, kids.ID, []string{"setting", search.KindMovie},
			[]string{"Toy Story@Kids", "Toys@Kids"}},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			scope := tc.scope
			if !scope.All && scope.Libraries == nil {
				scope.Libraries = []string{}
			}
			page, err := e.index.Search(e.ctx, search.Query{Text: "to", Kinds: tc.kinds, LibraryID: tc.lib, Scope: scope, Limit: 50})
			if err != nil {
				t.Fatal(err)
			}
			// "to" matches the titles, "kids" the library.
			got := byLib(page)
			want := []string{}
			for _, w := range tc.want {
				if !strings.HasPrefix(w, "Kids@") {
					want = append(want, w)
				}
			}
			sort.Strings(want)
			if !reflect.DeepEqual(got, want) {
				t.Errorf("hits = %q, want %q", got, want)
			}
			page, err = e.index.Search(e.ctx, search.Query{Text: "kids", Kinds: tc.kinds, LibraryID: tc.lib, Scope: scope, Limit: 50})
			if err != nil {
				t.Fatal(err)
			}
			wantLib := []string{}
			for _, w := range tc.want {
				if strings.HasPrefix(w, "Kids@") {
					wantLib = append(wantLib, w)
				}
			}
			if got := byLib(page); !reflect.DeepEqual(got, wantLib) {
				t.Errorf("library hits = %q, want %q", got, wantLib)
			}
		})
	}

	// Paging one hit at a time walks the same list, never stepping outside
	// the scope.
	scope := search.Scope{Libraries: []string{kids.ID}}
	var walked []string
	var after *search.Cursor
	for i := 0; i < 10; i++ {
		page, err := e.index.Search(e.ctx, search.Query{Text: "to", Scope: scope, After: after, Limit: 1})
		if err != nil {
			t.Fatal(err)
		}
		walked = append(walked, byLib(page)...)
		if page.Next == nil {
			break
		}
		after = page.Next
	}
	sort.Strings(walked)
	if want := []string{"Toy Story@Kids", "Toys@Kids"}; !reflect.DeepEqual(walked, want) {
		t.Errorf("paged hits = %q, want %q", walked, want)
	}
}

func TestPagingIsStable(t *testing.T) {
	e := newEnv(t)
	films := e.library("Films", catalog.KindMovies)
	shows := e.library("Shows", catalog.KindShows)
	for _, title := range []string{"Star Wars", "Stardust", "Star Trek", "A Star Is Born", "Starship Troopers", "Lone Star", "Stargate"} {
		e.movie(films, title, 2000, catalog.MovieUpdate{Overview: "stars"})
	}
	e.series(shows, "Star Trek", 1966, "The Man Trap", "Charlie X", "Where No Man Has Gone Before")
	e.series(shows, "Stargate SG-1", 1997, "Children of the Gods")

	full := e.search(search.Query{Text: "star", Limit: 50})
	var walked []search.Hit
	var after *search.Cursor
	for {
		page := e.search(search.Query{Text: "star", Limit: 2, After: after})
		walked = append(walked, page.Hits...)
		if page.Next == nil {
			break
		}
		after = page.Next
	}
	if len(walked) != len(full.Hits) {
		t.Fatalf("paged %d hits, want %d", len(walked), len(full.Hits))
	}
	for i := range walked {
		if walked[i].Kind != full.Hits[i].Kind || walked[i].ID != full.Hits[i].ID {
			t.Errorf("hit %d = %s %s, want %s %s", i, walked[i].Kind, walked[i].Title, full.Hits[i].Kind, full.Hits[i].Title)
		}
	}
	if full.Next != nil {
		t.Error("last page has a next cursor")
	}
}

func TestRebuildMatchesInlineIndex(t *testing.T) {
	e := newEnv(t)
	films := e.library("Films", catalog.KindMovies)
	shows := e.library("Shows", catalog.KindShows)
	e.movie(films, "Batman", 1989, catalog.MovieUpdate{Overview: "Gotham"})
	e.unmatchedMovie(films, "Bat Unmatched", 1990)
	e.series(shows, "Batwoman", 2019, "Pilot", "The Rabbit Hole")

	queries := []string{"bat", "gotham", "pilot", "s01e02", "shows"}
	before := map[string][]string{}
	for _, q := range queries {
		before[q] = titles(e.search(search.Query{Text: q}))
	}
	if err := e.index.Rebuild(e.ctx, nil); err != nil {
		t.Fatal(err)
	}
	for _, q := range queries {
		if got := titles(e.search(search.Query{Text: q})); !reflect.DeepEqual(got, before[q]) {
			t.Errorf("after rebuild %q = %q, want %q", q, got, before[q])
		}
	}

	// A schema version change rebuilds on the next start.
	if _, err := e.db.ExecContext(e.ctx, "UPDATE search_meta SET value = 'old' WHERE key = 'schema_version'"); err != nil {
		t.Fatal(err)
	}
	rebuilt, err := e.index.EnsureSchema(e.ctx)
	if err != nil || !rebuilt {
		t.Fatalf("EnsureSchema = %v, %v; want a rebuild", rebuilt, err)
	}
	for _, q := range queries {
		if got := titles(e.search(search.Query{Text: q})); !reflect.DeepEqual(got, before[q]) {
			t.Errorf("after schema rebuild %q = %q, want %q", q, got, before[q])
		}
	}
	if rebuilt, err := e.index.EnsureSchema(e.ctx); err != nil || rebuilt {
		t.Errorf("second EnsureSchema = %v, %v; want no rebuild", rebuilt, err)
	}
}

// TestLibraryTitleSearch covers the per-library ?q= on the index (task 13.6):
// alphabetical pages, unmatched titles included, folding the same on both
// drivers.
func TestLibraryTitleSearch(t *testing.T) {
	e := newEnv(t)
	films := e.library("Films", catalog.KindMovies)
	other := e.library("Other", catalog.KindMovies)
	e.movie(films, "Amélie", 2001, catalog.MovieUpdate{})
	e.unmatchedMovie(films, "Amelia", 2009)
	e.movie(films, "Batman", 1989, catalog.MovieUpdate{})
	e.movie(other, "Amélie", 2001, catalog.MovieUpdate{})

	list := func(q string) []string {
		rows, err := e.store.ListMoviesPage(e.ctx, catalog.MovieQuery{LibraryID: films.ID, Search: q, Limit: 10})
		if err != nil {
			t.Fatal(err)
		}
		out := []string{}
		for _, r := range rows {
			out = append(out, r.Title)
		}
		return out
	}
	if got, want := list("AME"), []string{"Amelia", "Amélie"}; !reflect.DeepEqual(got, want) {
		t.Errorf("?q=AME = %q, want %q", got, want)
	}
	if got, want := list("amelie"), []string{"Amélie"}; !reflect.DeepEqual(got, want) {
		t.Errorf("?q=amelie = %q, want %q", got, want)
	}
	if got := list("!!!"); len(got) != 0 {
		t.Errorf("?q=!!! = %q, want nothing", got)
	}

	shows := e.library("Shows", catalog.KindShows)
	e.series(shows, "Mad Men", 2007, "Smoke Gets in Your Eyes")
	rows, err := e.store.ListSeriesPage(e.ctx, catalog.SeriesQuery{LibraryID: shows.ID, Search: "mad", Limit: 10})
	if err != nil {
		t.Fatal(err)
	}
	if len(rows) != 1 || rows[0].Title != "Mad Men" {
		t.Errorf("series ?q=mad = %+v", rows)
	}
}
