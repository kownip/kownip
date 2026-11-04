package tmdbstub_test

import (
	"context"
	"net/http"
	"testing"

	"github.com/kownip/moss/internal/catalog/metadata"
	"github.com/kownip/moss/internal/catalog/metadata/tmdb"
	"github.com/kownip/moss/internal/catalog/metadata/tmdb/tmdbstub"
	"github.com/kownip/moss/internal/platform/secrets"
)

// The stub must answer moss's own TMDB client the way TMDB does.
func TestClientAgainstStub(t *testing.T) {
	stub := tmdbstub.Start(nil)
	defer stub.Close()
	c := tmdb.New(tmdb.Config{APIKey: secrets.New("stub-key"), BaseURL: stub.URL()})
	ctx := context.Background()

	cands, err := c.SearchMovie(ctx, metadata.Query{Title: "amelie"})
	if err != nil || len(cands) != 1 || cands[0].ExternalID != "194" || cands[0].Year != 2001 {
		t.Fatalf("search amelie = %+v, %v", cands, err)
	}
	cands, err = c.SearchMovie(ctx, metadata.Query{Title: "dune", Year: 2021})
	if err != nil || len(cands) != 1 || cands[0].ExternalID != "438631" {
		t.Fatalf("search dune 2021 = %+v, %v", cands, err)
	}
	info, err := c.Movie(ctx, "194")
	if err != nil {
		t.Fatal(err)
	}
	if info.Title != "Amélie" || info.OriginalTitle != "Le Fabuleux Destin d'Amélie Poulain" || len(info.Posters) == 0 {
		t.Errorf("movie = %+v", info)
	}
	if len(info.Aliases) != 1 || info.Aliases[0].Country != "US" || info.Aliases[0].Title != "Amelie from Montmartre" {
		t.Errorf("aliases = %+v", info.Aliases)
	}
	resp, err := http.Get(info.Posters[0].URL)
	if err != nil || resp.StatusCode != 200 || resp.Header.Get("Content-Type") != "image/png" {
		t.Errorf("poster %s = %v, %v", info.Posters[0].URL, resp, err)
	}

	series, err := c.SearchSeries(ctx, metadata.Query{Title: "breaking bad"})
	if err != nil || len(series) != 1 || series[0].ExternalID != "1396" {
		t.Fatalf("search series = %+v, %v", series, err)
	}
	season, err := c.Season(ctx, "1396", 1)
	if err != nil || len(season.Episodes) != 3 || season.Episodes[1].Title != "Cat's in the Bag..." {
		t.Fatalf("season = %+v, %v", season, err)
	}
	if _, err := c.Movie(ctx, "999999"); err == nil {
		t.Error("unknown movie found")
	}
	if n := stub.Calls("/search/movie"); n != 2 {
		t.Errorf("search calls = %d, want 2", n)
	}
}
