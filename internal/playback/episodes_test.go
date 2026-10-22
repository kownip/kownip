package playback

import (
	"context"
	"fmt"
	"testing"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/db"
)

// newShowStore opens an in-memory catalog with one show: season 0 has two
// specials, season 1 has three episodes, season 2 is empty and season 3 has one
// episode.
func newShowStore(t *testing.T) (*catalog.Store, map[string]catalog.Episode) {
	t.Helper()
	database, err := db.Open(config.Config{DBDriver: "sqlite", DBDSN: ":memory:"})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { database.Close() })
	if err := db.Migrate(context.Background(), database); err != nil {
		t.Fatal(err)
	}
	store := catalog.NewStore(database)
	ctx := context.Background()

	library := catalog.Library{Name: "Shows", Kind: catalog.KindShows, RootPath: "/media/shows"}
	if err := store.CreateLibrary(ctx, &library); err != nil {
		t.Fatal(err)
	}
	series := catalog.Series{LibraryID: library.ID, Title: "Show", SortTitle: "Show"}
	if err := store.CreateSeries(ctx, &series); err != nil {
		t.Fatal(err)
	}

	episodes := make(map[string]catalog.Episode)
	for _, seasonNumber := range []int{0, 1, 2, 3} {
		season := catalog.Season{SeriesID: series.ID, Number: seasonNumber}
		if err := store.CreateSeason(ctx, &season); err != nil {
			t.Fatal(err)
		}
		count := 0
		switch seasonNumber {
		case 0:
			count = 2
		case 1:
			count = 3
		case 3:
			count = 1
		}
		for number := 1; number <= count; number++ {
			ep := catalog.Episode{
				SeasonID: season.ID,
				SeriesID: series.ID,
				Number:   number,
				Title:    "Episode",
			}
			if err := store.SaveEpisode(ctx, &ep); err != nil {
				t.Fatal(err)
			}
			episodes[seasonNumberName(seasonNumber, number)] = ep
		}
	}
	return store, episodes
}

func seasonNumberName(season, number int) string {
	return fmt.Sprintf("%dx%d", season, number)
}

func TestFindNextEpisode(t *testing.T) {
	store, eps := newShowStore(t)
	ctx := context.Background()

	tests := []struct {
		name       string
		from       string
		want       string
		wantSeason int
		wantNumber int
		wantNone   bool
	}{
		{name: "same season", from: "0x1", want: "0x2", wantSeason: 0, wantNumber: 2},
		{name: "after specials", from: "0x2", want: "1x1", wantSeason: 1, wantNumber: 1},
		{name: "mid season", from: "1x1", want: "1x2", wantSeason: 1, wantNumber: 2},
		{name: "end of season rolls over", from: "1x3", want: "3x1", wantSeason: 3, wantNumber: 1},
		{name: "last episode", from: "3x1", wantNone: true},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			from := episode(t, eps, tc.from)
			next, ok, err := FindNextEpisode(ctx, store, from.ID)
			if err != nil {
				t.Fatal(err)
			}
			if tc.wantNone {
				if ok {
					t.Fatalf("next = %+v, want none", next)
				}
				return
			}
			if !ok {
				t.Fatalf("next = none, want %s", tc.want)
			}
			want := episode(t, eps, tc.want)
			if next.ID != want.ID || next.SeasonID != want.SeasonID || next.SeriesID != want.SeriesID {
				t.Errorf("next = %+v, want episode %+v", next, want)
			}
			if next.SeasonNumber != tc.wantSeason || next.Number != tc.wantNumber {
				t.Errorf("next numbering = S%dE%d, want S%dE%d",
					next.SeasonNumber, next.Number, tc.wantSeason, tc.wantNumber)
			}
		})
	}
}

func TestFindNextEpisodeUnknown(t *testing.T) {
	store, _ := newShowStore(t)
	next, ok, err := FindNextEpisode(context.Background(), store, "missing")
	if err != nil {
		t.Fatal(err)
	}
	if ok {
		t.Errorf("next = %+v, want none", next)
	}
}

func episode(t *testing.T, eps map[string]catalog.Episode, key string) catalog.Episode {
	t.Helper()
	ep, ok := eps[key]
	if !ok {
		t.Fatalf("no episode %q in fixture", key)
	}
	return ep
}
