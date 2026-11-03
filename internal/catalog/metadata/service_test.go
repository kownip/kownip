package metadata

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"reflect"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
)

var fixedNow = time.Date(2026, 1, 2, 3, 4, 5, 0, time.UTC)

func newSvc(t *testing.T, st Store, ps ...Provider) *Service {
	t.Helper()
	return NewService(st, ps, Config{DataDir: t.TempDir(), Now: func() time.Time { return fixedNow }})
}

func dune() catalog.Movie {
	return catalog.Movie{ID: "m1", LibraryID: "lib", Title: "Dune", Year: 2021, MatchStatus: catalog.MatchUnmatched}
}

func tmdbProvider(infos ...*MovieInfo) *fakeProvider {
	p := &fakeProvider{name: "tmdb", infos: map[string]*MovieInfo{}}
	for _, in := range infos {
		p.infos[in.ExternalID] = in
		p.search = append(p.search, Candidate{ExternalID: in.ExternalID, Title: in.Title, Year: in.Year, Popularity: 1})
	}
	return p
}

func TestRefreshMovieMatchesAndAppliesEveryField(t *testing.T) {
	info := &MovieInfo{
		Provider: "tmdb", ExternalID: "438631", OtherIDs: map[string]string{"imdb": "tt1160419"},
		Title: "The Dune", OriginalTitle: "Dune", OriginalLanguage: "en", Year: 2021,
		ReleaseDate: "2021-09-15", RuntimeS: 9300, Status: "Released", Overview: "Sand.",
		Tagline: "Beyond fear", Homepage: "https://dune.example", ContentRating: "PG-13", Adult: true,
		Ratings: []Rating{{"tmdb", 7.8, 123}, {"imdb", 8.0, 9}},
		Genres:  []string{"SF"}, Keywords: []string{"desert"}, ProductionCompanies: []string{"Legendary"},
		ProductionCountries: []string{"US"}, SpokenLanguages: []string{"en"}, CollectionName: "Dune Collection",
		Raw: []byte(`{"id":438631}`),
	}
	st := newFakeStore(dune())
	p := tmdbProvider(info)
	p.search = []Candidate{{ExternalID: "438631", Title: "Dune", Year: 2021, Popularity: 1}}
	svc := newSvc(t, st, p)

	out, err := svc.RefreshMovie(context.Background(), "m1")
	if err != nil || out != OutcomeMatched {
		t.Fatalf("out=%q err=%v", out, err)
	}
	want := catalog.MovieUpdate{
		Title: "The Dune", SortTitle: "dune", OriginalTitle: "Dune", OriginalLanguage: "en", Year: 2021,
		ReleaseDate: "2021-09-15", RuntimeS: 9300, Status: "Released", Overview: "Sand.",
		Tagline: "Beyond fear", Homepage: "https://dune.example", ContentRating: "PG-13", Adult: true,
		Ratings: json.RawMessage(`[{"source":"tmdb","value":7.8,"votes":123},{"source":"imdb","value":8,"votes":9}]`),
		Genres:  []string{"SF"}, Keywords: []string{"desert"}, ProductionCompanies: []string{"Legendary"},
		ProductionCountries: []string{"US"}, SpokenLanguages: []string{"en"}, CollectionName: "Dune Collection",
		MatchStatus: catalog.MatchMatched,
	}
	if len(st.applied) != 1 || !reflect.DeepEqual(st.applied[0], want) {
		t.Fatalf("applied = %+v\nwant      %+v", st.applied, want)
	}
	if got := st.ids["m1"]; !reflect.DeepEqual(got, map[string]string{"tmdb": "438631", "imdb": "tt1160419"}) {
		t.Errorf("external ids = %v", got)
	}
	d := st.data["m1"]["tmdb"]
	if string(d.Payload) != `{"id":438631}` || !d.FetchedAt.Equal(fixedNow) {
		t.Errorf("provider data = %+v", d)
	}
}

func TestRefreshMovieFallbacksAndNilRatings(t *testing.T) {
	st := newFakeStore(dune())
	p := tmdbProvider(&MovieInfo{ExternalID: "1", Title: "Dune"}) // no year, no ratings, no raw
	p.infos["1"].Title = ""
	p.search = []Candidate{{ExternalID: "1", Title: "Dune", Year: 2021, Popularity: 1}}
	svc := newSvc(t, st, p)
	if _, err := svc.RefreshMovie(context.Background(), "m1"); err != nil {
		t.Fatal(err)
	}
	u := st.applied[0]
	if u.Title != "Dune" || u.Year != 2021 || u.SortTitle != "dune" || u.Ratings != nil {
		t.Errorf("update = %+v", u)
	}
	if _, ok := st.data["m1"]["tmdb"]; ok {
		t.Error("empty Raw must not be saved")
	}
}

func TestLockedFieldsAreLeftToTheStore(t *testing.T) {
	m := dune()
	m.Overview = "mine"
	m.LockedFields = []string{"overview"}
	st := newFakeStore(m)
	p := tmdbProvider(&MovieInfo{ExternalID: "1", Title: "Dune", Year: 2021, Overview: "theirs"})
	svc := newSvc(t, st, p)
	if _, err := svc.RefreshMovie(context.Background(), "m1"); err != nil {
		t.Fatal(err)
	}
	if st.applied[0].Overview != "theirs" {
		t.Error("service must pass the value through; the store skips locked columns")
	}
	if got := st.movies["m1"].Overview; got != "mine" {
		t.Errorf("stored overview = %q", got)
	}
}

func TestStoredExternalIDSkipsSearch(t *testing.T) {
	st := newFakeStore(dune())
	st.ids["m1"] = map[string]string{"tmdb": "99"}
	p := tmdbProvider(&MovieInfo{ExternalID: "99", Title: "Dune", Year: 2021})
	svc := newSvc(t, st, p)
	out, err := svc.RefreshMovie(context.Background(), "m1")
	if err != nil || out != OutcomeMatched {
		t.Fatal(out, err)
	}
	if len(p.searches) != 0 || !slices.Equal(p.fetches, []string{"99"}) {
		t.Errorf("searches=%v fetches=%v", p.searches, p.fetches)
	}
}

func TestStoredIDNotFoundFallsBackToSearch(t *testing.T) {
	st := newFakeStore(dune())
	st.ids["m1"] = map[string]string{"tmdb": "gone"}
	p := tmdbProvider(&MovieInfo{ExternalID: "2", Title: "Dune", Year: 2021})
	p.notFound = map[string]bool{"gone": true}
	svc := newSvc(t, st, p)
	out, err := svc.RefreshMovie(context.Background(), "m1")
	if err != nil || out != OutcomeMatched {
		t.Fatal(out, err)
	}
	if len(p.searches) != 1 || st.ids["m1"]["tmdb"] != "2" {
		t.Errorf("searches=%v ids=%v", p.searches, st.ids["m1"])
	}
}

func TestManualSkipped(t *testing.T) {
	m := dune()
	m.MatchStatus = catalog.MatchManual
	st := newFakeStore(m)
	p := tmdbProvider(&MovieInfo{ExternalID: "1", Title: "Dune", Year: 2021})
	out, err := newSvc(t, st, p).RefreshMovie(context.Background(), "m1")
	if err != nil || out != OutcomeSkipped {
		t.Fatal(out, err)
	}
	if len(p.searches)+len(p.fetches) != 0 || st.writes != 0 {
		t.Error("manual movie must not be touched")
	}
}

func TestNotConfigured(t *testing.T) {
	good := func() *fakeProvider {
		p := tmdbProvider(&MovieInfo{ExternalID: "1", Title: "Dune", Year: 2021, Overview: "x"})
		return p
	}
	t.Run("all", func(t *testing.T) {
		st := newFakeStore(dune())
		a := &fakeProvider{name: "a", searchErr: ErrNotConfigured}
		b := &fakeProvider{name: "b", searchErr: ErrNotConfigured}
		out, err := newSvc(t, st, a, b).RefreshMovie(context.Background(), "m1")
		if err != nil || out != OutcomeSkipped || st.writes != 0 {
			t.Fatal(out, err, st.writes)
		}
	})
	t.Run("on stored id fetch", func(t *testing.T) {
		st := newFakeStore(dune())
		st.ids["m1"] = map[string]string{"a": "1"}
		a := &fakeProvider{name: "a", movieErr: ErrNotConfigured}
		out, err := newSvc(t, st, a).RefreshMovie(context.Background(), "m1")
		if err != nil || out != OutcomeSkipped {
			t.Fatal(out, err)
		}
	})
	t.Run("one", func(t *testing.T) {
		st := newFakeStore(dune())
		a := &fakeProvider{name: "a", searchErr: ErrNotConfigured}
		out, err := newSvc(t, st, a, good()).RefreshMovie(context.Background(), "m1")
		if err != nil || out != OutcomeMatched || st.applied[0].Overview != "x" {
			t.Fatal(out, err)
		}
	})
}

func TestProviderErrorWritesNothing(t *testing.T) {
	st := newFakeStore(dune())
	a := tmdbProvider(&MovieInfo{ExternalID: "1", Title: "Dune", Year: 2021})
	b := &fakeProvider{name: "b", searchErr: errors.New("boom")}
	out, err := newSvc(t, st, a, b).RefreshMovie(context.Background(), "m1")
	if err == nil || out != "" || st.writes != 0 {
		t.Fatal(out, err, st.writes)
	}
}

func TestUnmatchedWritesNothing(t *testing.T) {
	st := newFakeStore(dune())
	p := &fakeProvider{name: "tmdb", search: []Candidate{{ExternalID: "1", Title: "Dunkirk", Year: 2021, Popularity: 9}}}
	out, err := newSvc(t, st, p).RefreshMovie(context.Background(), "m1")
	if err != nil || out != OutcomeUnmatched || st.writes != 0 {
		t.Fatal(out, err, st.writes)
	}
	if len(p.fetches) != 0 {
		t.Error("no candidate accepted, so nothing to fetch")
	}
}

func TestUnknownMovie(t *testing.T) {
	_, err := newSvc(t, newFakeStore(), tmdbProvider()).RefreshMovie(context.Background(), "nope")
	if !errors.Is(err, catalog.ErrNotFound) {
		t.Errorf("err = %v", err)
	}
}

func TestMergePriorityAndGapFilling(t *testing.T) {
	st := newFakeStore(dune())
	a := &fakeProvider{name: "a", search: []Candidate{{ExternalID: "A", Title: "Dune", Year: 2021, Popularity: 1}}, infos: map[string]*MovieInfo{"A": {
		ExternalID: "A", Title: "A title", Overview: "A overview", Genres: []string{"ga"},
		Posters: []ImageRef{{URL: "http://a/p"}}, OtherIDs: map[string]string{"imdb": "ttA"},
	}}}
	b := &fakeProvider{name: "b", search: []Candidate{{ExternalID: "B", Title: "Dune", Year: 2021, Popularity: 1}}, infos: map[string]*MovieInfo{"B": {
		ExternalID: "B", Title: "B title", Overview: "B overview", Tagline: "B tag", RuntimeS: 60, Adult: true,
		Genres: []string{"gb"}, Keywords: []string{"kb"}, Ratings: []Rating{{"b", 1, 2}},
		Posters: []ImageRef{{URL: "http://b/p"}}, OtherIDs: map[string]string{"imdb": "ttB", "tvdb": "7"},
		Raw: []byte("rawB"),
	}}}
	svc := newSvc(t, st, a, b)
	if _, err := svc.RefreshMovie(context.Background(), "m1"); err != nil {
		t.Fatal(err)
	}
	u := st.applied[0]
	if u.Title != "A title" || u.Overview != "A overview" || !slices.Equal(u.Genres, []string{"ga"}) {
		t.Errorf("first provider must win: %+v", u)
	}
	if u.Tagline != "B tag" || u.RuntimeS != 60 || !u.Adult || !slices.Equal(u.Keywords, []string{"kb"}) ||
		string(u.Ratings) != `[{"source":"b","value":1,"votes":2}]` {
		t.Errorf("gaps must be filled: %+v", u)
	}
	want := map[string]string{"a": "A", "b": "B", "imdb": "ttA", "tvdb": "7"}
	if !reflect.DeepEqual(st.ids["m1"], want) {
		t.Errorf("ids = %v", st.ids["m1"])
	}
	if _, ok := st.data["m1"]["a"]; ok {
		t.Error("a has no raw")
	}
	if string(st.data["m1"]["b"].Payload) != "rawB" {
		t.Error("b raw missing")
	}
}

func TestMergeInfosImageOrder(t *testing.T) {
	m := mergeInfos([]*MovieInfo{
		{Posters: []ImageRef{{URL: "1"}, {URL: "2"}}, Backdrops: []ImageRef{{URL: "x"}}},
		{Posters: []ImageRef{{URL: "3"}}},
	})
	var urls []string
	for _, p := range m.Posters {
		urls = append(urls, p.URL)
	}
	if strings.Join(urls, ",") != "1,2,3" || len(m.Backdrops) != 1 {
		t.Errorf("%v %v", urls, m.Backdrops)
	}
}

func TestRefreshLibrary(t *testing.T) {
	mk := func(id, title string, status string) catalog.Movie {
		return catalog.Movie{ID: id, LibraryID: "lib", Title: title, Year: 2000, MatchStatus: status}
	}
	st := newFakeStore(
		mk("a", "Alpha", catalog.MatchUnmatched),
		mk("b", "Beta", catalog.MatchUnmatched),
		mk("c", "Gamma", catalog.MatchManual),
		mk("d", "Delta", catalog.MatchUnmatched),
		mk("e", "Epsilon", catalog.MatchUnmatched),
	)
	st.failGet["d"] = errors.New("db down")
	st.movies["other"] = catalog.Movie{ID: "other", LibraryID: "elsewhere", Title: "Alpha"}
	p := &fakeProvider{name: "tmdb", infos: map[string]*MovieInfo{}}
	p.search = []Candidate{{ExternalID: "1", Title: "Alpha", Year: 2000, Popularity: 1}}
	p.infos["1"] = &MovieInfo{ExternalID: "1", Title: "Alpha", Year: 2000}
	svc := newSvc(t, st, p)

	var got []Progress
	res, err := svc.RefreshLibrary(context.Background(), "lib", func(p Progress) { got = append(got, p) })
	if err != nil {
		t.Fatal(err)
	}
	if res.Matched != 1 || res.Unmatched != 2 || res.Skipped != 1 || res.Failed != 1 || len(res.Errors) != 1 ||
		!strings.Contains(res.Errors[0], "db down") {
		t.Errorf("result = %+v", res)
	}
	wantP := []Progress{{0, 5}, {1, 5}, {2, 5}, {3, 5}, {4, 5}, {5, 5}}
	if !reflect.DeepEqual(got, wantP) {
		t.Errorf("progress = %v", got)
	}
	if _, err := svc.RefreshLibrary(context.Background(), "lib", nil); err != nil {
		t.Errorf("nil report: %v", err)
	}
}

func TestRefreshLibraryCapsErrors(t *testing.T) {
	const movies = maxErrors + 5
	var all []catalog.Movie
	for i := 0; i < movies; i++ {
		all = append(all, catalog.Movie{ID: fmt.Sprintf("m%03d", i), LibraryID: "lib", Title: "Movie", MatchStatus: catalog.MatchUnmatched})
	}
	st := newFakeStore(all...)
	for _, m := range all {
		st.failGet[m.ID] = errors.New("db down")
	}
	svc := newSvc(t, st, &fakeProvider{name: "tmdb"})

	res, err := svc.RefreshLibrary(context.Background(), "lib", nil)
	if err != nil {
		t.Fatal(err)
	}
	if res.Failed != movies || res.ErrorsTotal != movies || len(res.Errors) != maxErrors {
		t.Errorf("failed=%d errors_total=%d kept=%d", res.Failed, res.ErrorsTotal, len(res.Errors))
	}
	b, err := json.Marshal(res)
	if err != nil {
		t.Fatal(err)
	}
	var wire struct {
		Errors      []string `json:"errors"`
		ErrorsTotal int      `json:"errors_total"`
	}
	if err := json.Unmarshal(b, &wire); err != nil {
		t.Fatal(err)
	}
	if len(wire.Errors) != maxErrors || wire.ErrorsTotal != movies {
		t.Errorf("wire errors=%d errors_total=%d", len(wire.Errors), wire.ErrorsTotal)
	}
}

func TestRefreshLibraryCancel(t *testing.T) {
	st := newFakeStore(
		catalog.Movie{ID: "a", LibraryID: "lib", Title: "Alpha"},
		catalog.Movie{ID: "b", LibraryID: "lib", Title: "Beta"},
		catalog.Movie{ID: "c", LibraryID: "lib", Title: "Gamma"},
	)
	p := &fakeProvider{name: "tmdb"}
	svc := newSvc(t, st, p)
	ctx, cancel := context.WithCancel(context.Background())
	var done []int
	res, err := svc.RefreshLibrary(ctx, "lib", func(p Progress) {
		done = append(done, p.Done)
		if p.Done == 1 {
			cancel()
		}
	})
	if !errors.Is(err, context.Canceled) {
		t.Fatalf("err = %v", err)
	}
	if res.Unmatched != 1 || !slices.Equal(done, []int{0, 1}) {
		t.Errorf("res=%+v done=%v", res, done)
	}
}

func TestUnsafeMovieIDRejected(t *testing.T) {
	for _, id := range []string{"", ".", "..", "../x", "a/b", `a\b`, "/etc"} {
		st := newFakeStore(catalog.Movie{ID: id, Title: "Dune"})
		p := tmdbProvider(&MovieInfo{ExternalID: "1", Title: "Dune"})
		out, err := newSvc(t, st, p).RefreshMovie(context.Background(), id)
		if err == nil || out != "" || st.writes != 0 || len(p.searches) != 0 {
			t.Errorf("id %q: out=%q err=%v", id, out, err)
		}
	}
}
