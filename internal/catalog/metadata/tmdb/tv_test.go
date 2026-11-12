package tmdb

import (
	"context"
	"errors"
	"net/http"
	"reflect"
	"testing"

	"github.com/kownip/moss/internal/catalog/metadata"
)

// The tv*.json fixtures are hand-written from memory and have not been checked
// against the live API. That is verification debt (docs/PLAN.md, task V.1).

func TestSearchSeries(t *testing.T) {
	tests := []struct {
		name     string
		q        metadata.Query
		wantYear string
	}{
		{"with year", metadata.Query{Title: "Game of Thrones", Year: 2011}, "2011"},
		{"without year", metadata.Query{Title: "Game of Thrones"}, ""},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			f := newFake(t)
			got, err := f.client(keyed()).SearchSeries(context.Background(), tt.q)
			if err != nil {
				t.Fatal(err)
			}
			want := []metadata.Candidate{
				{ExternalID: "1399", Title: "Game of Thrones", Year: 2011, Popularity: 500, OriginalTitle: "Game of Thrones", Date: "2011-04-17"},
				{ExternalID: "94997", Title: "House of the Dragon", Year: 2022, Popularity: 300, OriginalTitle: "House of the Dragon", Date: "2022-08-21"},
			}
			if !reflect.DeepEqual(got, want) {
				t.Fatalf("got %+v, want %+v", got, want)
			}
			q := f.last().URL.Query()
			if q.Get("query") != "Game of Thrones" || q.Get("language") != "en-US" {
				t.Errorf("query = %v", q)
			}
			if _, has := q["first_air_date_year"]; has != (tt.wantYear != "") || q.Get("first_air_date_year") != tt.wantYear {
				t.Errorf("first_air_date_year = %q (present=%v), want %q", q.Get("first_air_date_year"), has, tt.wantYear)
			}
		})
	}
}

func TestSeriesMapping(t *testing.T) {
	f := newFake(t)
	got, err := f.client(keyed()).Series(context.Background(), "1399")
	if err != nil {
		t.Fatal(err)
	}
	if string(got.Raw) != string(fixture(t, "tv.json")) {
		t.Error("Raw differs from the response body")
	}
	seasons := got.Seasons
	got.Raw, got.Posters, got.Backdrops, got.Seasons = nil, nil, nil, nil
	want := &metadata.SeriesInfo{
		Provider:            "tmdb",
		ExternalID:          "1399",
		OtherIDs:            map[string]string{"imdb": "tt0944947", "tvdb": "121361", "wikidata": "Q23572"},
		Title:               "Game of Thrones",
		OriginalTitle:       "Game of Thrones",
		OriginalLanguage:    "en",
		Year:                2011,
		FirstAirDate:        "2011-04-17",
		Status:              "Ended",
		Overview:            "Noble families fight for the Iron Throne.",
		Tagline:             "Winter Is Coming",
		Homepage:            "https://www.hbo.com/game-of-thrones",
		ContentRating:       "TV-MA",
		Ratings:             []metadata.Rating{{Source: "tmdb", Value: 8.4, Votes: 22000}},
		Genres:              []string{"Drama", "Fantasy"},
		Keywords:            []string{"based on novel", "dragons"},
		ProductionCompanies: []string{"HBO", "Television 360"},
		ProductionCountries: []string{"United States of America"},
		SpokenLanguages:     []string{"English"},
		Networks:            []string{"HBO"},
	}
	if !reflect.DeepEqual(got, want) {
		t.Errorf("got  %+v\nwant %+v", got, want)
	}
	wantSeasons := []metadata.SeasonInfo{
		{Number: 1, Title: "Season 1", Overview: "The first season.", AirDate: "2011-04-17"},
		{Number: 2, Title: "Season 2", Overview: "The second season.", AirDate: "2012-04-01"},
	}
	if !reflect.DeepEqual(seasons, wantSeasons) {
		t.Errorf("seasons = %+v, want %+v", seasons, wantSeasons)
	}

	q := f.reqs[0].URL.Query()
	if q.Get("append_to_response") != "keywords,images,external_ids,content_ratings,alternative_titles,translations,aggregate_credits" ||
		q.Get("include_image_language") != "en,null" || q.Get("language") != "en-US" {
		t.Errorf("series query = %v", q)
	}
}

func TestSeriesImages(t *testing.T) {
	f := newFake(t)
	got, err := f.client(keyed()).Series(context.Background(), "1399")
	if err != nil {
		t.Fatal(err)
	}
	const base = "https://image.tmdb.org/t/p/"
	wantPosters := []metadata.ImageRef{
		{URL: base + "w780/tv_p_en_high.jpg", Width: 1000, Height: 1500, Language: "en"},
		{URL: base + "w780/tv_p_null.jpg", Width: 2000, Height: 3000},
		{URL: base + "w780/tv_p_de.jpg", Width: 1500, Height: 2250, Language: "de"},
	}
	wantBackdrops := []metadata.ImageRef{
		{URL: base + "original/tv_bd_null_high.jpg", Width: 1920, Height: 1080},
		{URL: base + "original/tv_bd_null_low.jpg", Width: 1920, Height: 1080},
		{URL: base + "original/tv_bd_fr.jpg", Width: 1920, Height: 1080, Language: "fr"},
	}
	if !reflect.DeepEqual(got.Posters, wantPosters) {
		t.Errorf("posters = %+v", got.Posters)
	}
	if !reflect.DeepEqual(got.Backdrops, wantBackdrops) {
		t.Errorf("backdrops = %+v", got.Backdrops)
	}
}

func TestSeriesContentRating(t *testing.T) {
	tests := []struct {
		region, want string
	}{
		{"", "TV-MA"}, // default US
		{"DE", "16"},
		{"de", "16"}, // case-insensitive
		{"JP", ""},   // region absent
	}
	for _, tt := range tests {
		t.Run(tt.region+"->"+tt.want, func(t *testing.T) {
			f := newFake(t)
			cfg := keyed()
			cfg.Region = tt.region
			got, err := f.client(cfg).Series(context.Background(), "1399")
			if err != nil {
				t.Fatal(err)
			}
			if got.ContentRating != tt.want {
				t.Errorf("ContentRating = %q, want %q", got.ContentRating, tt.want)
			}
		})
	}
}

func TestSeasonMapping(t *testing.T) {
	f := newFake(t)
	got, err := f.client(keyed()).Season(context.Background(), "1399", 1)
	if err != nil {
		t.Fatal(err)
	}
	const base = "https://image.tmdb.org/t/p/"
	want := &metadata.SeasonInfo{
		Provider: "tmdb",
		SeriesID: "1399",
		Number:   1,
		Title:    "Season 1",
		Overview: "The first season.",
		AirDate:  "2011-04-17",
		Posters:  []metadata.ImageRef{{URL: base + "w780/s1_poster.jpg"}},
		Episodes: []metadata.EpisodeInfo{
			{
				ExternalID: "63056", SeasonNumber: 1, Number: 1, Title: "Winter Is Coming",
				Overview: "Ned Stark is asked to serve the king.", AirDate: "2011-04-17", RuntimeS: 62 * 60,
				Stills: []metadata.ImageRef{{URL: base + "w300/still_ep1.jpg"}},
			},
			{
				ExternalID: "63057", SeasonNumber: 1, Number: 2, Title: "The Kingsroad",
				Overview: "The Starks head south.", AirDate: "2011-04-24", RuntimeS: 56 * 60,
				Stills: []metadata.ImageRef{{URL: base + "w300/still_ep2.jpg"}},
			},
			{
				ExternalID: "63058", SeasonNumber: 1, Number: 3, Title: "Lord Snow",
				Overview: "Ned arrives in King's Landing.", AirDate: "2011-05-01", RuntimeS: 58 * 60,
			},
		},
	}
	if !reflect.DeepEqual(got, want) {
		t.Errorf("got  %+v\nwant %+v", got, want)
	}
	if q := f.reqs[0].URL.Query(); q.Get("language") != "en-US" {
		t.Errorf("season query = %v", q)
	}
	if n := f.count("/configuration"); n != 1 {
		t.Errorf("configuration fetched %d times, want 1", n)
	}
}

func TestSeriesNotFound(t *testing.T) {
	f := newFake(t)
	c := f.client(keyed())
	if _, err := c.Series(context.Background(), "999"); !errors.Is(err, metadata.ErrNotFound) {
		t.Fatalf("err = %v, want ErrNotFound", err)
	}
	if _, err := c.Series(context.Background(), "../configuration"); !errors.Is(err, metadata.ErrNotFound) {
		t.Fatalf("bad id: err = %v, want ErrNotFound", err)
	}
	if n := f.count("/configuration"); n != 0 {
		t.Fatalf("bad id reached the server")
	}
}

func TestSeasonNotFound(t *testing.T) {
	f := newFake(t)
	c := f.client(keyed())
	if _, err := c.Season(context.Background(), "1399", 2); !errors.Is(err, metadata.ErrNotFound) {
		t.Fatalf("err = %v, want ErrNotFound", err)
	}
	for _, tc := range []struct {
		id     string
		season int
	}{
		{"../configuration", 1},
		{"1399", -1},
		{"0", 1},
	} {
		if _, err := c.Season(context.Background(), tc.id, tc.season); !errors.Is(err, metadata.ErrNotFound) {
			t.Errorf("Season(%q, %d): err = %v, want ErrNotFound", tc.id, tc.season, err)
		}
	}
	if n := f.count("/configuration"); n != 0 {
		t.Fatalf("bad ids reached the server")
	}
}

func TestTVNotConfigured(t *testing.T) {
	f := newFake(t)
	c := f.client(Config{})
	if _, err := c.SearchSeries(context.Background(), metadata.Query{Title: "x"}); !errors.Is(err, metadata.ErrNotConfigured) {
		t.Errorf("SearchSeries err = %v", err)
	}
	if _, err := c.Series(context.Background(), "1399"); !errors.Is(err, metadata.ErrNotConfigured) {
		t.Errorf("Series err = %v", err)
	}
	if _, err := c.Season(context.Background(), "1399", 1); !errors.Is(err, metadata.ErrNotConfigured) {
		t.Errorf("Season err = %v", err)
	}
	if len(f.reqs) != 0 {
		t.Errorf("server saw %d requests, want 0", len(f.reqs))
	}
}

func TestSeasonStillSizeFallback(t *testing.T) {
	f := newFake(t)
	f.override = func(w http.ResponseWriter, r *http.Request) bool {
		if r.URL.Path != "/configuration" {
			return false
		}
		w.Write([]byte(`{"images":{"secure_base_url":"https://img.example/p/","poster_sizes":["w92","original"],"backdrop_sizes":["w300"],"still_sizes":["w185"]}}`))
		return true
	}
	got, err := f.client(keyed()).Season(context.Background(), "1399", 1)
	if err != nil {
		t.Fatal(err)
	}
	if u := got.Posters[0].URL; u != "https://img.example/p/original/s1_poster.jpg" {
		t.Errorf("poster url = %s", u)
	}
	if u := got.Episodes[0].Stills[0].URL; u != "https://img.example/p/original/still_ep1.jpg" {
		t.Errorf("still url = %s", u)
	}
}
