package metadata

import (
	"context"
	"errors"
	"reflect"
	"slices"
	"strings"
	"testing"

	"github.com/kownip/moss/internal/catalog"
)

func seriesStore() *fakeStore {
	st := newFakeStore()
	st.series["s1"] = catalog.Series{
		ID: "s1", LibraryID: "lib", Title: "game of thrones", Year: 2011, MatchStatus: catalog.MatchUnmatched,
	}
	st.seriesOrder = append(st.seriesOrder, "s1")
	st.seasons["s1"] = []catalog.Season{
		{ID: "se1", SeriesID: "s1", Number: 1},
		{ID: "se2", SeriesID: "s1", Number: 2},
	}
	st.episodes["se1"] = []catalog.Episode{
		{ID: "ep1", SeasonID: "se1", SeriesID: "s1", Number: 1, Title: "old 1", AbsoluteNumber: 100},
		{ID: "ep2", SeasonID: "se1", SeriesID: "s1", Number: 2, Title: "old 2", AbsoluteNumber: 7},
		{ID: "ep3", SeasonID: "se1", SeriesID: "s1", Number: 3, Title: "old 3"},
	}
	st.episodes["se2"] = []catalog.Episode{
		{ID: "ep4", SeasonID: "se2", SeriesID: "s1", Number: 1, Title: "old 4"},
	}
	return st
}

func tmdbSeriesProvider(info *SeriesInfo, seasons map[int]*SeasonInfo) *fakeProvider {
	p := &fakeProvider{
		name:         "tmdb",
		series:       map[string]*SeriesInfo{info.ExternalID: info},
		seriesSearch: []Candidate{{ExternalID: info.ExternalID, Title: info.Title, Year: info.Year, Popularity: 1}},
		seasons:      map[string]map[int]*SeasonInfo{info.ExternalID: seasons},
	}
	return p
}

func TestRefreshSeriesAppliesEveryField(t *testing.T) {
	srv := newImgServer(t)
	st := seriesStore()
	info := &SeriesInfo{
		Provider: "tmdb", ExternalID: "1399", OtherIDs: map[string]string{"imdb": "tt0944947"},
		Title: "Game of Thrones", OriginalTitle: "Game of Thrones", OriginalLanguage: "en", Year: 2011,
		FirstAirDate: "2011-04-17", Status: "Ended", Overview: "Noble families fight.",
		Tagline: "Winter Is Coming", Homepage: "https://hbo.example", ContentRating: "TV-MA",
		Ratings: []Rating{{Source: "tmdb", Value: 8.4, Votes: 22000}},
		Genres:  []string{"Drama"}, Keywords: []string{"dragons"}, ProductionCompanies: []string{"HBO"},
		ProductionCountries: []string{"US"}, SpokenLanguages: []string{"English"}, Networks: []string{"HBO"},
		Posters:   []ImageRef{{URL: srv.URL + "/poster"}},
		Backdrops: []ImageRef{{URL: srv.URL + "/backdrop"}},
		Raw:       []byte(`{"id":1399}`),
	}
	s1 := &SeasonInfo{
		Provider: "tmdb", SeriesID: "1399", Number: 1, Title: "Season 1",
		Posters: []ImageRef{{URL: srv.URL + "/poster"}},
		Episodes: []EpisodeInfo{
			{Number: 1, Title: "Winter Is Coming", Overview: "Ned.", AirDate: "2011-04-17", RuntimeS: 3720,
				Stills: []ImageRef{{URL: srv.URL + "/poster"}}},
			// No title and no absolute number: the stored values survive.
			{Number: 2, Overview: "The kingsroad.", AirDate: "2011-04-24", RuntimeS: 3360},
		},
	}
	s2 := &SeasonInfo{
		Provider: "tmdb", SeriesID: "1399", Number: 2, Title: "Season 2",
		Episodes: []EpisodeInfo{{Number: 1, Title: "The North Remembers", RuntimeS: 3180}},
	}
	p := tmdbSeriesProvider(info, map[int]*SeasonInfo{1: s1, 2: s2})
	svc := newSvc(t, st, p)

	out, err := svc.RefreshSeries(context.Background(), "s1")
	if err != nil || out != OutcomeMatched {
		t.Fatalf("out=%q err=%v", out, err)
	}
	want := catalog.SeriesUpdate{
		Title: "Game of Thrones", SortTitle: "game of thrones", OriginalTitle: "Game of Thrones",
		OriginalLanguage: "en", Year: 2011, FirstAirDate: "2011-04-17", Status: "Ended",
		Overview: "Noble families fight.", Tagline: "Winter Is Coming", Homepage: "https://hbo.example",
		ContentRating: "TV-MA",
		Ratings:       []byte(`[{"source":"tmdb","value":8.4,"votes":22000}]`),
		Genres:        []string{"Drama"}, Keywords: []string{"dragons"}, ProductionCompanies: []string{"HBO"},
		ProductionCountries: []string{"US"}, SpokenLanguages: []string{"English"}, Networks: []string{"HBO"},
		MatchStatus: catalog.MatchMatched,
	}
	if len(st.seriesApplied) != 1 || !reflect.DeepEqual(st.seriesApplied[0], want) {
		t.Fatalf("applied = %+v\nwant      %+v", st.seriesApplied, want)
	}
	if got := st.ids["s1"]; !reflect.DeepEqual(got, map[string]string{"tmdb": "1399", "imdb": "tt0944947"}) {
		t.Errorf("external ids = %v", got)
	}
	d := st.seriesData["s1"]["tmdb"]
	if string(d.Payload) != `{"id":1399}` || !d.FetchedAt.Equal(fixedNow) {
		t.Errorf("provider data = %+v", d)
	}

	// Episodes match by number; ones the provider does not list are untouched.
	wantEpisodes := []catalog.EpisodeUpdate{
		{AbsoluteNumber: 100, Title: "Winter Is Coming", Overview: "Ned.", AirDate: "2011-04-17", RuntimeS: 3720, MatchStatus: catalog.MatchMatched},
		{AbsoluteNumber: 7, Title: "old 2", Overview: "The kingsroad.", AirDate: "2011-04-24", RuntimeS: 3360, MatchStatus: catalog.MatchMatched},
		{AbsoluteNumber: 0, Title: "The North Remembers", RuntimeS: 3180, MatchStatus: catalog.MatchMatched},
	}
	if !reflect.DeepEqual(st.episodeApplied, wantEpisodes) {
		t.Errorf("episodes = %+v\nwant      %+v", st.episodeApplied, wantEpisodes)
	}
	if got := st.episodes["se1"][2]; got.Title != "old 3" || got.MatchStatus != "" {
		t.Errorf("unmatched episode was touched: %+v", got)
	}

	// Images are stored per owner the way movie images are.
	kinds := func(owner string) map[string]catalog.Image {
		m := map[string]catalog.Image{}
		for _, img := range st.images[owner] {
			m[img.Kind] = img
		}
		return m
	}
	ser := kinds("s1")
	if ser[catalog.ImagePoster].FilePath != "images/s1/poster.jpg" ||
		ser[catalog.ImageBackdrop].FilePath != "images/s1/backdrop.jpg" ||
		ser[catalog.ImagePoster].OwnerKind != catalog.OwnerSeries {
		t.Errorf("series images = %+v", ser)
	}
	if got := kinds("se1")[catalog.ImagePoster]; got.OwnerKind != catalog.OwnerSeason || got.FilePath != "images/se1/poster.jpg" {
		t.Errorf("season image = %+v", got)
	}
	for _, id := range []string{"ep1"} {
		if got := kinds(id)[catalog.ImageThumb]; got.OwnerKind != catalog.OwnerEpisode || got.FilePath != "images/"+id+"/thumb.jpg" {
			t.Errorf("%s thumb = %+v", id, got)
		}
	}
	if _, ok := kinds("ep2")[catalog.ImageThumb]; ok {
		t.Error("episode without a still got an image")
	}
	if _, ok := kinds("ep4")[catalog.ImageThumb]; ok {
		t.Error("episode without a still got an image")
	}
}

func TestRefreshSeriesUsesStoredIDSkipsSearch(t *testing.T) {
	st := seriesStore()
	st.ids["s1"] = map[string]string{"tmdb": "99"}
	p := tmdbSeriesProvider(&SeriesInfo{ExternalID: "99", Title: "Game of Thrones", Year: 2011}, nil)
	svc := newSvc(t, st, p)
	out, err := svc.RefreshSeries(context.Background(), "s1")
	if err != nil || out != OutcomeMatched {
		t.Fatal(out, err)
	}
	if len(p.searches) != 0 || !slices.Equal(p.seriesFetches, []string{"99"}) {
		t.Errorf("searches=%v fetches=%v", p.searches, p.seriesFetches)
	}
}

func TestRefreshSeriesStoredIDNotFoundFallsBackToSearch(t *testing.T) {
	st := seriesStore()
	st.ids["s1"] = map[string]string{"tmdb": "gone"}
	p := tmdbSeriesProvider(&SeriesInfo{ExternalID: "2", Title: "Game of Thrones", Year: 2011}, nil)
	p.seriesNotFound = map[string]bool{"gone": true}
	out, err := newSvc(t, st, p).RefreshSeries(context.Background(), "s1")
	if err != nil || out != OutcomeMatched {
		t.Fatal(out, err)
	}
	if len(p.searches) != 1 || st.ids["s1"]["tmdb"] != "2" {
		t.Errorf("searches=%v ids=%v", p.searches, st.ids["s1"])
	}
}

func TestRefreshSeriesManualSkipped(t *testing.T) {
	st := seriesStore()
	ser := st.series["s1"]
	ser.MatchStatus = catalog.MatchManual
	st.series["s1"] = ser
	p := tmdbSeriesProvider(&SeriesInfo{ExternalID: "1", Title: "Game of Thrones", Year: 2011}, nil)
	out, err := newSvc(t, st, p).RefreshSeries(context.Background(), "s1")
	if err != nil || out != OutcomeSkipped {
		t.Fatal(out, err)
	}
	if len(p.searches)+len(p.seriesFetches) != 0 || st.writes != 0 {
		t.Error("manual series must not be touched")
	}
}

func TestRefreshSeriesUnmatchedWritesNothing(t *testing.T) {
	st := seriesStore()
	p := &fakeProvider{
		name:         "tmdb",
		seriesSearch: []Candidate{{ExternalID: "1", Title: "Dunkirk", Year: 2011, Popularity: 9}},
	}
	out, err := newSvc(t, st, p).RefreshSeries(context.Background(), "s1")
	if err != nil || out != OutcomeUnmatched || st.writes != 0 {
		t.Fatal(out, err, st.writes)
	}
	if len(p.seriesFetches) != 0 {
		t.Error("no candidate accepted, so nothing to fetch")
	}
}

func TestRefreshSeriesProviderErrorWritesNothing(t *testing.T) {
	st := seriesStore()
	p := &fakeProvider{name: "tmdb", seriesSearchErr: errors.New("boom")}
	out, err := newSvc(t, st, p).RefreshSeries(context.Background(), "s1")
	if err == nil || out != "" || st.writes != 0 {
		t.Fatal(out, err, st.writes)
	}
}

func TestRefreshSeriesNotConfiguredSkips(t *testing.T) {
	st := seriesStore()
	p := &fakeProvider{name: "tmdb", seriesSearchErr: ErrNotConfigured}
	out, err := newSvc(t, st, p).RefreshSeries(context.Background(), "s1")
	if err != nil || out != OutcomeSkipped || st.writes != 0 {
		t.Fatal(out, err, st.writes)
	}
}

func TestRefreshSeriesLockedFields(t *testing.T) {
	st := seriesStore()
	ser := st.series["s1"]
	ser.Overview = "mine"
	ser.LockedFields = []string{"overview"}
	st.series["s1"] = ser
	st.episodes["se1"][0].Overview = "my episode"
	st.episodes["se1"][0].LockedFields = []string{"overview"}
	p := tmdbSeriesProvider(&SeriesInfo{ExternalID: "1", Title: "Game of Thrones", Year: 2011, Overview: "theirs"}, map[int]*SeasonInfo{
		1: {Number: 1, Episodes: []EpisodeInfo{{Number: 1, Title: "Pilot", Overview: "their episode"}}},
	})
	if _, err := newSvc(t, st, p).RefreshSeries(context.Background(), "s1"); err != nil {
		t.Fatal(err)
	}
	if st.seriesApplied[0].Overview != "theirs" {
		t.Error("service must pass the value through; the store skips locked columns")
	}
	if got := st.series["s1"].Overview; got != "mine" {
		t.Errorf("stored series overview = %q", got)
	}
	if got := st.episodes["se1"][0].Overview; got != "my episode" {
		t.Errorf("stored episode overview = %q", got)
	}
	if got := st.episodes["se1"][0].Title; got != "Pilot" {
		t.Errorf("unlocked episode title = %q", got)
	}
}

func TestRefreshSeriesUnknownSeasonSkipped(t *testing.T) {
	st := seriesStore()
	p := tmdbSeriesProvider(&SeriesInfo{ExternalID: "1", Title: "Game of Thrones", Year: 2011}, map[int]*SeasonInfo{
		1: {Number: 1, Episodes: []EpisodeInfo{{Number: 1, Title: "Pilot"}}},
	})
	out, err := newSvc(t, st, p).RefreshSeries(context.Background(), "s1")
	if err != nil || out != OutcomeMatched {
		t.Fatal(out, err)
	}
	if len(st.episodeApplied) != 1 || st.episodeApplied[0].Title != "Pilot" {
		t.Errorf("episodes = %+v", st.episodeApplied)
	}
	if got := st.episodes["se2"][0]; got.Title != "old 4" {
		t.Errorf("season 2 was touched: %+v", got)
	}
}

func TestRefreshSeriesSeasonErrorLeavesMatched(t *testing.T) {
	st := seriesStore()
	p := tmdbSeriesProvider(&SeriesInfo{ExternalID: "1", Title: "Game of Thrones", Year: 2011}, nil)
	p.seasonErr = errors.New("boom")
	out, err := newSvc(t, st, p).RefreshSeries(context.Background(), "s1")
	if err == nil || out != OutcomeMatched {
		t.Fatal(out, err)
	}
	if len(st.seriesApplied) != 1 {
		t.Error("series metadata was not applied before the season failed")
	}
}

func TestRefreshSeriesLibrary(t *testing.T) {
	st := newFakeStore()
	statuses := map[string]string{
		"s1": catalog.MatchUnmatched,
		"s2": catalog.MatchUnmatched,
		"s3": catalog.MatchManual,
		"s4": catalog.MatchUnmatched,
	}
	for id, status := range statuses {
		st.series[id] = catalog.Series{ID: id, LibraryID: "lib", Title: "Show " + id, Year: 2000, MatchStatus: status}
		st.seriesOrder = append(st.seriesOrder, id)
	}
	st.failGet["s4"] = errors.New("db down")
	p := tmdbSeriesProvider(&SeriesInfo{ExternalID: "1", Title: "Show s1", Year: 2000}, nil)
	svc := newSvc(t, st, p)

	var got []Progress
	res, err := svc.RefreshSeriesLibrary(context.Background(), "lib", func(p Progress) { got = append(got, p) })
	if err != nil {
		t.Fatal(err)
	}
	if res.Matched != 1 || res.Unmatched != 1 || res.Skipped != 1 || res.Failed != 1 || len(res.Errors) != 1 ||
		!strings.Contains(res.Errors[0], "db down") {
		t.Errorf("result = %+v", res)
	}
	wantP := []Progress{{0, 4}, {1, 4}, {2, 4}, {3, 4}, {4, 4}}
	if !reflect.DeepEqual(got, wantP) {
		t.Errorf("progress = %v", got)
	}
}

func TestRefreshSeriesLibraryCancel(t *testing.T) {
	st := newFakeStore()
	for _, id := range []string{"a", "b", "c"} {
		st.series[id] = catalog.Series{ID: id, LibraryID: "lib", Title: "Show " + id}
		st.seriesOrder = append(st.seriesOrder, id)
	}
	svc := newSvc(t, st, &fakeProvider{name: "tmdb"})
	ctx, cancel := context.WithCancel(context.Background())
	var done []int
	_, err := svc.RefreshSeriesLibrary(ctx, "lib", func(p Progress) {
		done = append(done, p.Done)
		if p.Done == 1 {
			cancel()
		}
	})
	if !errors.Is(err, context.Canceled) {
		t.Fatalf("err = %v", err)
	}
	if !slices.Equal(done, []int{0, 1}) {
		t.Errorf("done = %v", done)
	}
}

func TestRefreshSeriesUnsafeIDRejected(t *testing.T) {
	for _, id := range []string{"", ".", "..", "../x", "a/b", `a\b`, "/etc"} {
		st := seriesStore()
		st.series[id] = catalog.Series{ID: id, Title: "Show"}
		p := tmdbSeriesProvider(&SeriesInfo{ExternalID: "1", Title: "Show"}, nil)
		out, err := newSvc(t, st, p).RefreshSeries(context.Background(), id)
		if err == nil || out != "" || st.writes != 0 || len(p.searches) != 0 {
			t.Errorf("id %q: out=%q err=%v", id, out, err)
		}
	}
}

func TestMergedSeriesFillsGaps(t *testing.T) {
	m := mergeSeriesInfos([]*SeriesInfo{
		{Title: "A", Networks: []string{"n"}, Posters: []ImageRef{{URL: "1"}}, OtherIDs: map[string]string{"imdb": "ttA"}},
		{Title: "B", Overview: "b", Genres: []string{"g"}, Keywords: []string{"k"}, Networks: []string{"other"},
			Posters: []ImageRef{{URL: "2"}}, OtherIDs: map[string]string{"imdb": "ttB", "tvdb": "7"}},
	})
	if m.Title != "A" || m.Overview != "b" || !slices.Equal(m.Genres, []string{"g"}) ||
		!slices.Equal(m.Keywords, []string{"k"}) || !slices.Equal(m.Networks, []string{"n"}) {
		t.Errorf("merged = %+v", m)
	}
	if len(m.Posters) != 2 || !reflect.DeepEqual(m.OtherIDs, map[string]string{"imdb": "ttA", "tvdb": "7"}) {
		t.Errorf("merged images/ids = %+v %v", m.Posters, m.OtherIDs)
	}
}
