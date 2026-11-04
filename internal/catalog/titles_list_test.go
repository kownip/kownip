package catalog

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/db"
)

// clockStore is newTestStore with a clock that moves one second per write, so
// added_at orders the titles a test creates.
func clockStore(t *testing.T) *Store {
	t.Helper()
	s := newTestStore(t)
	var tick int64
	s.now = func() time.Time {
		tick++
		return time.UnixMilli(1_700_000_000_000 + tick*1000)
	}
	return s
}

// rated is a ratings list with one TMDB value.
func rated(v float64) json.RawMessage {
	return json.RawMessage(fmt.Sprintf(`[{"source":"tmdb","value":%v,"votes":10}]`, v))
}

// titleWorld is the fixture of the title list tests: two movie libraries and a
// shows library, three movies and one series, all with a live file. Movies are
// created in the order Alpha, Bravo, Charlie; the series last, as Delta.
type titleWorld struct {
	films, films2, shows  Library
	alpha, bravo, charlie Movie
	delta                 Series
}

func mustShowsLibrary(t *testing.T, s *Store, name string) Library {
	t.Helper()
	l := Library{Name: name, Kind: KindShows, RootPath: "/media/" + name}
	if err := s.CreateLibrary(context.Background(), &l); err != nil {
		t.Fatal(err)
	}
	return l
}

func mustMovieLibrary(t *testing.T, s *Store, name string) Library {
	t.Helper()
	l := Library{Name: name, Kind: KindMovies, RootPath: "/media/" + name}
	if err := s.CreateLibrary(context.Background(), &l); err != nil {
		t.Fatal(err)
	}
	return l
}

// setMovie writes the provider-derived fields a title list reads.
func setMovie(t *testing.T, s *Store, m Movie, release string, ratings json.RawMessage, genres ...string) {
	t.Helper()
	u := MovieUpdate{Title: m.Title, SortTitle: m.SortTitle, Year: m.Year, ReleaseDate: release,
		Ratings: ratings, Genres: genres, MatchStatus: MatchMatched}
	if err := s.ApplyMovieMetadata(context.Background(), m.ID, u); err != nil {
		t.Fatal(err)
	}
}

// setSeries writes the provider-derived fields of a series a title list reads.
func setSeries(t *testing.T, s *Store, ser Series, firstAir string, ratings json.RawMessage, genres ...string) {
	t.Helper()
	u := SeriesUpdate{Title: ser.Title, SortTitle: ser.SortTitle, Year: ser.Year, FirstAirDate: firstAir,
		Ratings: ratings, Genres: genres, MatchStatus: MatchMatched}
	if err := s.ApplySeriesMetadata(context.Background(), ser.ID, u); err != nil {
		t.Fatal(err)
	}
}

// mustPlayableSeries gives ser one probed episode, so it is listed.
func mustPlayableSeries(t *testing.T, s *Store, lib Library, ser Series) {
	t.Helper()
	season := mustSeason(t, s, ser, 1)
	ep := mustEpisode(t, s, season, 1, "Pilot")
	f := mustEpisodeFile(t, s, lib, ep, "s01e01.mkv")
	f.ProbedAt = time.UnixMilli(2000)
	if err := s.SaveVideoFile(context.Background(), &f, nil); err != nil {
		t.Fatal(err)
	}
}

func newTitleWorld(t *testing.T, s *Store) titleWorld {
	t.Helper()
	w := titleWorld{
		films:  mustMovieLibrary(t, s, "Films"),
		films2: mustMovieLibrary(t, s, "Films two"),
		shows:  mustShowsLibrary(t, s, "Shows"),
	}
	w.alpha = mustMovie(t, s, w.films, "Alpha", 2001)
	w.bravo = mustMovie(t, s, w.films, "Bravo", 2005)
	w.charlie = mustMovie(t, s, w.films2, "Charlie", 2005)
	w.delta = mustSeries(t, s, w.shows, "Delta", 2003)
	mustProbedFile(t, s, w.films, w.alpha, "alpha.mkv")
	mustProbedFile(t, s, w.films, w.bravo, "bravo.mkv")
	mustProbedFile(t, s, w.films2, w.charlie, "charlie.mkv")
	mustPlayableSeries(t, s, w.shows, w.delta)

	setMovie(t, s, w.alpha, "2001-05-01", rated(7.5), "Anime", "Drama")
	setMovie(t, s, w.bravo, "2005-06-01", rated(9.1), "Drama")
	setMovie(t, s, w.charlie, "", nil, "Anime") // no date and no rating: sorts last
	setSeries(t, s, w.delta, "2003-03-03", rated(9.5), "Anime")
	return w
}

// titleNames is the title of each listing, in order.
func titleNames(rows []TitleListing) []string {
	var out []string
	for _, l := range rows {
		if l.Kind == TitleSeries {
			out = append(out, l.Series.Title)
		} else {
			out = append(out, l.Movie.Title)
		}
	}
	return out
}

func allScope() TitleScope { return TitleScope{All: true} }

func TestTitleListSortsAcrossLibraries(t *testing.T) {
	ctx := context.Background()
	s := clockStore(t)
	newTitleWorld(t, s)

	cases := []struct {
		sort TitleSort
		want []string
	}{
		{SortAddedDesc, []string{"Delta", "Charlie", "Bravo", "Alpha"}},
		{SortReleaseDesc, []string{"Bravo", "Delta", "Alpha", "Charlie"}},
		{SortRatingDesc, []string{"Delta", "Bravo", "Alpha", "Charlie"}},
		{SortTitle, []string{"Alpha", "Bravo", "Charlie", "Delta"}},
	}
	for _, c := range cases {
		rows, err := s.ListTitles(ctx, TitleQuery{Scope: allScope(), Sort: c.sort, Limit: 10})
		if err != nil {
			t.Fatalf("%s: %v", c.sort, err)
		}
		if got := titleNames(rows); !reflect.DeepEqual(got, c.want) {
			t.Errorf("%s = %v, want %v", c.sort, got, c.want)
		}
	}
}

func TestTitleListPagesByKeyWithoutRepeats(t *testing.T) {
	ctx := context.Background()
	s := clockStore(t)
	newTitleWorld(t, s)

	for _, sort := range []TitleSort{SortAddedDesc, SortReleaseDesc, SortRatingDesc, SortTitle} {
		full, err := s.ListTitles(ctx, TitleQuery{Scope: allScope(), Sort: sort, Limit: 10})
		if err != nil {
			t.Fatal(err)
		}
		var got []string
		var after *TitleCursor
		for pages := 0; pages < 10; pages++ {
			page, err := s.ListTitles(ctx, TitleQuery{Scope: allScope(), Sort: sort, After: after, Limit: 1})
			if err != nil {
				t.Fatalf("%s page %d: %v", sort, pages, err)
			}
			if len(page) == 0 {
				break
			}
			got = append(got, titleNames(page)...)
			last := page[len(page)-1]
			after = &TitleCursor{Sort: sort, Key: last.Key, ID: last.ID()}
		}
		if want := titleNames(full); !reflect.DeepEqual(got, want) {
			t.Errorf("%s paged = %v, want %v", sort, got, want)
		}
	}
}

func TestTitleListScopeAndFiltersAreAnded(t *testing.T) {
	ctx := context.Background()
	s := clockStore(t)
	w := newTitleWorld(t, s)
	// The tag table has no write API; a test writes the row directly.
	if _, err := s.conn.ExecContext(ctx, s.q("INSERT INTO title_tags (title_kind, title_id, tag, added_at) VALUES (?, ?, ?, ?)"),
		TitleMovie, w.alpha.ID, "favourite", 1); err != nil {
		t.Fatal(err)
	}
	if _, err := s.conn.ExecContext(ctx, s.q("INSERT INTO title_tags (title_kind, title_id, tag, added_at) VALUES (?, ?, ?, ?)"),
		TitleSeries, w.delta.ID, "favourite", 2); err != nil {
		t.Fatal(err)
	}

	films := []string{w.films.ID}
	shows := []string{w.shows.ID}
	cases := []struct {
		name   string
		scope  TitleScope
		filter TitleFilter
		want   []string
	}{
		{"nothing visible", TitleScope{}, TitleFilter{}, nil},
		{"scope limits", TitleScope{Libraries: films}, TitleFilter{}, []string{"Bravo", "Alpha"}},
		{"filter cannot widen the scope", TitleScope{Libraries: films}, TitleFilter{LibraryIDs: shows}, nil},
		{"admin filters by library", allScope(), TitleFilter{LibraryIDs: shows}, []string{"Delta"}},
		{"kind movie", allScope(), TitleFilter{Kind: TitleMovie}, []string{"Charlie", "Bravo", "Alpha"}},
		{"kind series", allScope(), TitleFilter{Kind: TitleSeries}, []string{"Delta"}},
		{"year", allScope(), TitleFilter{Year: 2005}, []string{"Charlie", "Bravo"}},
		{"genre", allScope(), TitleFilter{Genre: "Anime"}, []string{"Delta", "Charlie", "Alpha"}},
		{"genre and year and library", allScope(), TitleFilter{Genre: "Anime", Year: 2001, LibraryIDs: films}, []string{"Alpha"}},
		{"genre is exact", allScope(), TitleFilter{Genre: "Ani"}, nil},
		{"tag", allScope(), TitleFilter{Tag: "favourite"}, []string{"Delta", "Alpha"}},
		{"tag and kind", allScope(), TitleFilter{Tag: "favourite", Kind: TitleMovie}, []string{"Alpha"}},
		{"collection never matches a series", allScope(), TitleFilter{CollectionID: "none", Kind: TitleSeries}, nil},
	}
	for _, c := range cases {
		rows, err := s.ListTitles(ctx, TitleQuery{Scope: c.scope, Filter: c.filter, Sort: SortAddedDesc, Limit: 10})
		if err != nil {
			t.Fatalf("%s: %v", c.name, err)
		}
		if got := titleNames(rows); !reflect.DeepEqual(got, c.want) {
			t.Errorf("%s = %v, want %v", c.name, got, c.want)
		}
	}
}

func TestTitleListSearchNeedsOneLibrary(t *testing.T) {
	ctx := context.Background()
	s := clockStore(t)
	w := newTitleWorld(t, s)

	rows, err := s.ListTitles(ctx, TitleQuery{Scope: allScope(), Filter: TitleFilter{LibraryIDs: []string{w.films.ID}},
		Sort: SortTitle, Search: "brav", Limit: 10})
	if err != nil {
		t.Fatal(err)
	}
	if got := titleNames(rows); !reflect.DeepEqual(got, []string{"Bravo"}) {
		t.Errorf("search in one library = %v", got)
	}
	if _, err := s.ListTitles(ctx, TitleQuery{Scope: allScope(), Sort: SortTitle, Search: "brav", Limit: 10}); err == nil {
		t.Error("search across every library: want an error")
	}
}

func TestTitleListRejectsBadCursors(t *testing.T) {
	ctx := context.Background()
	s := clockStore(t)
	newTitleWorld(t, s)

	cases := []struct {
		name  string
		sort  TitleSort
		after TitleCursor
	}{
		{"cursor from another sort", SortTitle, TitleCursor{Sort: SortAddedDesc, Key: "1", ID: "x"}},
		{"rating key is not a number", SortRatingDesc, TitleCursor{Sort: SortRatingDesc, Key: "high", ID: "x"}},
		{"added key is not an integer", SortAddedDesc, TitleCursor{Sort: SortAddedDesc, Key: "soon", ID: "x"}},
	}
	for _, c := range cases {
		after := c.after
		_, err := s.ListTitles(ctx, TitleQuery{Scope: allScope(), Sort: c.sort, After: &after, Limit: 2})
		if !errors.Is(err, ErrBadCursor) {
			t.Errorf("%s: err = %v, want ErrBadCursor", c.name, err)
		}
	}
	if err := (TitleCursor{Sort: SortRatingDesc, Key: "high"}).Valid(); !errors.Is(err, ErrBadCursor) {
		t.Errorf("a rating key that is not a number: Valid = %v", err)
	}
	if err := (TitleCursor{Sort: SortTitle, Key: "Alpha"}).Valid(); err != nil {
		t.Errorf("a title key: Valid = %v", err)
	}
}

func TestBackfillRatingsSetsMissingScores(t *testing.T) {
	ctx := context.Background()
	s := clockStore(t)
	newTitleWorld(t, s)
	// A catalog from before migration 0010: ratings stored, rating not set.
	for _, table := range []string{"movies", "series"} {
		if _, err := s.conn.ExecContext(ctx, s.q("UPDATE "+table+" SET rating = NULL")); err != nil {
			t.Fatal(err)
		}
	}

	n, err := s.BackfillRatings(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if n != 3 { // Alpha, Bravo and Delta have a rating; Charlie has none
		t.Errorf("backfilled %d rows, want 3", n)
	}
	rows, err := s.ListTitles(ctx, TitleQuery{Scope: allScope(), Sort: SortRatingDesc, Limit: 10})
	if err != nil {
		t.Fatal(err)
	}
	if got := titleNames(rows); !reflect.DeepEqual(got, []string{"Delta", "Bravo", "Alpha", "Charlie"}) {
		t.Errorf("rating order after backfill = %v", got)
	}
	if n, _ := s.BackfillRatings(ctx); n != 0 {
		t.Errorf("second backfill set %d rows, want 0", n)
	}
}

// TestTitleListPlansUseIndexes checks, on SQLite, that every sort and the
// filters it may combine with read their rows from an index in order: no
// temp b-tree sorts the matching rows. Postgres has no EXPLAIN check here.
func TestTitleListPlansUseIndexes(t *testing.T) {
	ctx := context.Background()
	s := clockStore(t)
	if db.IsPostgres(s.conn) {
		t.Skip("plan check is SQLite only")
	}
	newTitleWorld(t, s)

	sorts := []TitleSort{SortAddedDesc, SortReleaseDesc, SortRatingDesc, SortTitle}
	filters := map[string]TitleFilter{
		"none":       {},
		"year":       {Year: 2005},
		"collection": {CollectionID: "c1"},
		"tag":        {Tag: "favourite"},
	}
	for _, sort := range sorts {
		for _, kind := range []string{TitleMovie, TitleSeries} {
			for _, library := range []string{"", "lib"} {
				for name, filter := range filters {
					// A collection holds few titles: its members sort in memory.
					if name == "collection" && (kind == TitleSeries || sort != SortAddedDesc) {
						continue
					}
					q := TitleQuery{Scope: allScope(), Filter: filter, Sort: sort, Limit: 10}
					query, args, err := s.titleBranchSQL(q, titleBranch{kind: kind, library: library})
					if err != nil {
						t.Fatal(err)
					}
					plan := s.explain(t, ctx, query, args)
					if strings.Contains(plan, "TEMP B-TREE") {
						t.Errorf("sort %s, %s, library %q, filter %s sorts in memory:\n%s", sort, kind, library, name, plan)
					}
				}
			}
		}
	}
}

// explain returns the detail column of the query plan, one step per line.
func (s *Store) explain(t *testing.T, ctx context.Context, query string, args []any) string {
	t.Helper()
	rows, err := s.conn.QueryContext(ctx, s.q("EXPLAIN QUERY PLAN "+query), args...)
	if err != nil {
		t.Fatalf("explain: %v\n%s", err, query)
	}
	defer rows.Close()
	var lines []string
	for rows.Next() {
		var id, parent, notused int
		var detail string
		if err := rows.Scan(&id, &parent, &notused, &detail); err != nil {
			t.Fatal(err)
		}
		lines = append(lines, detail)
	}
	return strings.Join(lines, "\n")
}
