package search_test

import (
	"reflect"
	"testing"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/metadata"
	"github.com/kownip/moss/internal/catalog/metadata/tmdb"
	"github.com/kownip/moss/internal/catalog/metadata/tmdb/tmdbstub"
	"github.com/kownip/moss/internal/catalog/search"
	"github.com/kownip/moss/internal/platform/secrets"
)

// TestMetadataRefreshLinksTitles runs a real metadata refresh against the
// TMDB stand-in (never the real API): the movie, series, seasons and episodes
// get titles_metadata rows with the provider's aliases, and the aliases are
// searchable through the library's entries.
func TestMetadataRefreshLinksTitles(t *testing.T) {
	e := newEnv(t)
	stub := tmdbstub.Start(nil)
	defer stub.Close()
	provider := tmdb.New(tmdb.Config{APIKey: secrets.New("stub"), BaseURL: stub.URL()})
	svc := metadata.NewService(e.store, []metadata.Provider{provider}, metadata.Config{DataDir: t.TempDir()})

	films := e.library("Films", catalog.KindMovies)
	m := e.unmatchedMovie(films, "Amelie", 2001)
	if out, err := svc.RefreshMovie(e.ctx, m.ID); err != nil || out != metadata.OutcomeMatched {
		t.Fatalf("refresh movie = %v, %v", out, err)
	}
	row, err := e.store.TitleMetadataByProvider(e.ctx, "tmdb", "194")
	if err != nil {
		t.Fatal(err)
	}
	if row.Title != "Amélie" || !row.Detailed || len(row.Aliases) != 1 || row.PosterURL == "" {
		t.Errorf("movie row = %+v", row)
	}
	links, _ := e.store.TitleLinks(e.ctx, row.ID)
	if len(links) != 1 || links[0].OwnerID != m.ID {
		t.Errorf("movie links = %+v", links)
	}
	// The US alternative title is searchable on the owned entry.
	if got := titles(e.search(search.Query{Text: "montmartre"})); !reflect.DeepEqual(got, []string{"Amélie"}) {
		t.Errorf("montmartre = %q", got)
	}

	shows := e.library("Shows", catalog.KindShows)
	ser := catalog.Series{LibraryID: shows.ID, Title: "Breaking Bad", SortTitle: "breaking bad", Year: 2008}
	if err := e.store.CreateSeries(e.ctx, &ser); err != nil {
		t.Fatal(err)
	}
	season := catalog.Season{SeriesID: ser.ID, Number: 1}
	if err := e.store.CreateSeason(e.ctx, &season); err != nil {
		t.Fatal(err)
	}
	ep := catalog.Episode{SeasonID: season.ID, SeriesID: ser.ID, Number: 2, Title: ""}
	if err := e.store.SaveEpisode(e.ctx, &ep); err != nil {
		t.Fatal(err)
	}
	e.file(shows, catalog.OwnerEpisode, ep.ID, "Breaking Bad/S01E02.mkv")
	if out, err := svc.RefreshSeries(e.ctx, ser.ID); err != nil || out != metadata.OutcomeMatched {
		t.Fatalf("refresh series = %v, %v", out, err)
	}
	seriesRow, err := e.store.TitleMetadataByProvider(e.ctx, "tmdb", "1396")
	if err != nil {
		t.Fatal(err)
	}
	epRow, err := e.store.TitleMetadataByProvider(e.ctx, "tmdb", "1396/s1e2")
	if err != nil {
		t.Fatal(err)
	}
	if epRow.Kind != catalog.TitleEpisode || epRow.ParentID != seriesRow.ID || epRow.Title != "Cat's in the Bag..." ||
		epRow.SeasonNumber != 1 || epRow.EpisodeNumber != 2 {
		t.Errorf("episode row = %+v", epRow)
	}
	if _, err := e.store.TitleMetadataByProvider(e.ctx, "tmdb", "1396/s1"); err != nil {
		t.Errorf("season row: %v", err)
	}
	// The episode now has its title and is searchable; its series row is not
	// a discovery hit, since a visible library holds it.
	page := e.search(search.Query{Text: "cats in the bag"})
	if len(page.Hits) != 1 || page.Hits[0].Kind != search.KindEpisode || page.Hits[0].Discovery {
		t.Errorf("episode search = %+v", page.Hits)
	}
	page = e.search(search.Query{Text: "breaking bad"})
	if len(page.Hits) != 1 || page.Hits[0].Discovery {
		t.Errorf("series search = %+v", page.Hits)
	}
}
