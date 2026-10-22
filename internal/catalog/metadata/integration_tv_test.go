package metadata_test

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/metadata"
)

// TestRefreshSeriesEndToEnd wires the real TMDB client, SQLite store and
// service, mirroring TestRefreshEndToEnd for shows.
func TestRefreshSeriesEndToEnd(t *testing.T) {
	ctx := context.Background()
	w := newWorld(t, apiKey)
	lib := catalog.Library{Name: "Shows", Kind: catalog.KindShows, RootPath: t.TempDir()}
	if err := w.store.CreateLibrary(ctx, &lib); err != nil {
		t.Fatal(err)
	}
	series := catalog.Series{LibraryID: lib.ID, Title: "game of thrones", SortTitle: "game of thrones", Year: 2011}
	if err := w.store.CreateSeries(ctx, &series); err != nil {
		t.Fatal(err)
	}
	s1 := catalog.Season{SeriesID: series.ID, Number: 1}
	s2 := catalog.Season{SeriesID: series.ID, Number: 2}
	for _, s := range []*catalog.Season{&s1, &s2} {
		if err := w.store.CreateSeason(ctx, s); err != nil {
			t.Fatal(err)
		}
	}
	ep1 := catalog.Episode{SeasonID: s1.ID, SeriesID: series.ID, Number: 1, Title: "Episode 1", AbsoluteNumber: 101}
	ep3 := catalog.Episode{SeasonID: s1.ID, SeriesID: series.ID, Number: 3, Title: "Episode 3"}
	epS2 := catalog.Episode{SeasonID: s2.ID, SeriesID: series.ID, Number: 1, Title: "Season 2 episode"}
	for _, ep := range []*catalog.Episode{&ep1, &ep3, &epS2} {
		if err := w.store.SaveEpisode(ctx, ep); err != nil {
			t.Fatal(err)
		}
	}

	out, err := w.svc.RefreshSeries(ctx, series.ID)
	if err != nil || out != metadata.OutcomeMatched {
		t.Fatalf("RefreshSeries = %v, %v; want matched", out, err)
	}

	got, err := w.store.GetSeries(ctx, series.ID)
	if err != nil {
		t.Fatal(err)
	}
	checks := map[string][2]any{
		"Title":         {got.Title, "Game of Thrones"},
		"SortTitle":     {got.SortTitle, "game of thrones"},
		"Year":          {got.Year, 2011},
		"MatchStatus":   {got.MatchStatus, catalog.MatchMatched},
		"Overview":      {got.Overview, "Noble families fight for the Iron Throne."},
		"Tagline":       {got.Tagline, "Winter Is Coming"},
		"ContentRating": {got.ContentRating, "TV-MA"},
		"FirstAirDate":  {got.FirstAirDate, "2011-04-17"},
		"OriginalLang":  {got.OriginalLanguage, "en"},
		"Status":        {got.Status, "Ended"},
		"Genres":        {strings.Join(got.Genres, ","), "Drama,Fantasy"},
		"Keywords":      {strings.Join(got.Keywords, ","), "based on novel,dragons"},
		"Companies":     {strings.Join(got.ProductionCompanies, ","), "HBO,Television 360"},
		"Networks":      {strings.Join(got.Networks, ","), "HBO"},
		"Languages":     {strings.Join(got.SpokenLanguages, ","), "English"},
	}
	for name, c := range checks {
		if c[0] != c[1] {
			t.Errorf("%s = %v, want %v", name, c[0], c[1])
		}
	}
	if got.MetadataUpdatedAt.IsZero() {
		t.Error("MetadataUpdatedAt not set")
	}
	var ratings []struct {
		Source string
		Value  float64
		Votes  int
	}
	if err := json.Unmarshal(got.Ratings, &ratings); err != nil || len(ratings) != 1 ||
		ratings[0].Source != "tmdb" || ratings[0].Value != 8.4 || ratings[0].Votes != 22000 {
		t.Errorf("Ratings = %s, %v", got.Ratings, err)
	}

	ids, err := w.store.ExternalIDs(ctx, catalog.OwnerSeries, series.ID)
	if err != nil || ids["tmdb"] != "1399" || ids["imdb"] != "tt0944947" || ids["tvdb"] != "121361" {
		t.Errorf("ExternalIDs = %v, %v", ids, err)
	}
	raw, fetched, err := w.store.SeriesProviderData(ctx, series.ID, "tmdb")
	if err != nil || string(raw) != string(readFixture(t, "tv.json")) || fetched.IsZero() {
		t.Errorf("series provider data stored wrongly: %d bytes, %v", len(raw), err)
	}

	// Episodes are matched by number; the season the provider does not know is
	// left alone.
	for _, tc := range []struct {
		ep      catalog.Episode
		title   string
		runtime int
		abs     int
	}{
		{ep1, "Winter Is Coming", 62 * 60, 101},
		{ep3, "Lord Snow", 58 * 60, 0},
	} {
		ep, err := w.store.GetEpisode(ctx, tc.ep.ID)
		if err != nil {
			t.Fatal(err)
		}
		if ep.Title != tc.title || ep.RuntimeS != tc.runtime || ep.AbsoluteNumber != tc.abs ||
			ep.MatchStatus != catalog.MatchMatched || ep.AirDate == "" {
			t.Errorf("episode %d = %+v", tc.ep.Number, ep)
		}
	}
	if ep, _ := w.store.GetEpisode(ctx, epS2.ID); ep.Title != "Season 2 episode" || ep.MatchStatus != catalog.MatchUnmatched {
		t.Errorf("unknown season was applied: %+v", ep)
	}

	// Images follow the movie layout: files under images/<owner id>/.
	wantImages := map[string]string{
		series.ID: "/t/p/w780/tv_p_en_high.jpg", // poster
		s1.ID:     "/t/p/w780/s1_poster.jpg",    // season poster
		ep1.ID:    "/t/p/w300/still_ep1.jpg",    // episode still
	}
	for owner, want := range wantImages {
		kind := catalog.OwnerMovie
		switch owner {
		case series.ID:
			kind = catalog.OwnerSeries
		case s1.ID:
			kind = catalog.OwnerSeason
		case ep1.ID:
			kind = catalog.OwnerEpisode
		}
		imgs, err := w.store.ListImages(ctx, kind, owner)
		if err != nil || len(imgs) == 0 {
			t.Fatalf("images for %s = %+v, %v", owner, imgs, err)
		}
		found := false
		for _, img := range imgs {
			if !strings.HasSuffix(img.SourceURL, want) {
				continue
			}
			found = true
			if filepath.IsAbs(img.FilePath) || !strings.HasPrefix(img.FilePath, "images/"+owner+"/") {
				t.Errorf("FilePath = %q", img.FilePath)
			}
			body, err := os.ReadFile(filepath.Join(w.dataDir, filepath.FromSlash(img.FilePath)))
			if err != nil || !strings.HasPrefix(string(body), "JPEGDATA:/t/p/") {
				t.Errorf("%s file = %q, %v", img.Kind, body, err)
			}
		}
		if !found {
			t.Errorf("no image ending in %s for %s: %+v", want, owner, imgs)
		}
	}
	if imgs, _ := w.store.ListImages(ctx, catalog.OwnerSeason, s2.ID); len(imgs) != 0 {
		t.Errorf("unknown season got images: %+v", imgs)
	}

	// A second refresh uses the stored id and downloads nothing.
	searches, downloads, seasons := w.tvSearches.Load(), w.images.Load(), w.tvSeasons.Load()
	if out, err := w.svc.RefreshSeries(ctx, series.ID); err != nil || out != metadata.OutcomeMatched {
		t.Fatalf("second RefreshSeries = %v, %v", out, err)
	}
	if w.tvSearches.Load() != searches {
		t.Error("second refresh searched again instead of using the stored id")
	}
	if w.images.Load() != downloads {
		t.Error("second refresh downloaded the images again")
	}
	if w.tvSeasons.Load() != seasons+1 {
		t.Errorf("season fetches = %d, want %d", w.tvSeasons.Load(), seasons+1)
	}
}
