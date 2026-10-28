package catalog

import (
	"context"
	"errors"
	"testing"
	"time"
)

// countsFor returns the counts row for one library.
func countsFor(t *testing.T, s *Store, lib Library) LibraryCounts {
	t.Helper()
	all, err := s.LibraryCounts(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	for _, c := range all {
		if c.LibraryID == lib.ID {
			return c
		}
	}
	t.Fatalf("no counts row for library %s", lib.ID)
	return LibraryCounts{}
}

func TestLibraryCountsEmptyLibraries(t *testing.T) {
	s := newTestStore(t)
	movies := mustLibrary(t, s)
	shows := mustShowLibrary(t, s)

	all, err := s.LibraryCounts(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if len(all) != 2 {
		t.Fatalf("got %d rows, want 2: %+v", len(all), all)
	}
	for _, c := range all {
		if c != (LibraryCounts{LibraryID: c.LibraryID}) {
			t.Errorf("library %s has nonzero counts: %+v", c.LibraryID, c)
		}
	}
	if got := countsFor(t, s, movies); got != (LibraryCounts{LibraryID: movies.ID}) {
		t.Errorf("movies library = %+v, want all zeros", got)
	}
	if got := countsFor(t, s, shows); got != (LibraryCounts{LibraryID: shows.ID}) {
		t.Errorf("shows library = %+v, want all zeros", got)
	}
}

func TestLibraryCountsPerLibrary(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)

	films := mustLibrary(t, s)
	other := Library{Name: "Other", Kind: KindMovies, RootPath: "/media/other"}
	if err := s.CreateLibrary(ctx, &other); err != nil {
		t.Fatal(err)
	}
	shows := mustShowLibrary(t, s)

	// films: three movies, one of each match state, with one probed, one
	// unprobed and one removed file.
	unmatched := mustMovie(t, s, films, "Unmatched", 2000)
	mustProbedFile(t, s, films, unmatched, "unmatched.mkv")
	matched := Movie{LibraryID: films.ID, Title: "Matched", SortTitle: "Matched",
		MatchStatus: MatchMatched}
	if err := s.CreateMovie(ctx, &matched); err != nil {
		t.Fatal(err)
	}
	mustFile(t, s, films, matched, "matched.mkv", nil)
	manual := Movie{LibraryID: films.ID, Title: "Manual", SortTitle: "Manual",
		MatchStatus: MatchManual}
	if err := s.CreateMovie(ctx, &manual); err != nil {
		t.Fatal(err)
	}
	removed := mustFile(t, s, films, manual, "removed.mkv", nil)
	if err := s.MarkFileRemoved(ctx, removed.ID, time.UnixMilli(3000)); err != nil {
		t.Fatal(err)
	}

	// other: one matched movie with no file, so nothing may leak from films.
	if err := s.CreateMovie(ctx, &Movie{LibraryID: other.ID, Title: "Solo",
		SortTitle: "Solo", MatchStatus: MatchMatched}); err != nil {
		t.Fatal(err)
	}

	// shows: two series (one unmatched, one manual) and three episodes.
	unmatchedSeries := mustSeries(t, s, shows, "Unmatched Show", 2001)
	unmatchedSeason := mustSeason(t, s, unmatchedSeries, 1)
	mustEpisode(t, s, unmatchedSeason, 1, "One")
	mustEpisode(t, s, unmatchedSeason, 2, "Two")
	manualSeries := mustSeries(t, s, shows, "Manual Show", 2002)
	if err := s.SetSeriesMatchStatus(ctx, manualSeries.ID, MatchManual); err != nil {
		t.Fatal(err)
	}
	manualSeason := mustSeason(t, s, manualSeries, 1)
	ep := mustEpisode(t, s, manualSeason, 1, "Three")
	epFile := mustEpisodeFile(t, s, shows, ep, "manual-1.mkv")
	if err := s.MarkFileRemoved(ctx, epFile.ID, time.UnixMilli(3000)); err != nil {
		t.Fatal(err)
	}
	mustEpisodeFile(t, s, shows, ep, "manual-1b.mkv")

	want := map[string]LibraryCounts{
		films.ID: {LibraryID: films.ID, Movies: 3, Files: 2, Unprobed: 1, Unmatched: 1, SizeBytes: 200},
		other.ID: {LibraryID: other.ID, Movies: 1, Unmatched: 0},
		shows.ID: {LibraryID: shows.ID, Series: 2, Seasons: 2, Episodes: 3, Files: 1, Unprobed: 1, Unmatched: 1, SizeBytes: 100},
	}
	for id, w := range want {
		if got := countsFor(t, s, Library{ID: id}); got != w {
			t.Errorf("library %s = %+v, want %+v", id, got, w)
		}
		got, err := s.LibraryCountsFor(ctx, id)
		if err != nil {
			t.Fatalf("LibraryCountsFor(%s): %v", id, err)
		}
		if got != w {
			t.Errorf("LibraryCountsFor(%s) = %+v, want %+v", id, got, w)
		}
	}
	if _, err := s.LibraryCountsFor(ctx, "missing"); !errors.Is(err, ErrNotFound) {
		t.Errorf("LibraryCountsFor(missing) error = %v, want ErrNotFound", err)
	}
}

func TestLibraryCountsNoLibraries(t *testing.T) {
	s := newTestStore(t)

	got, err := s.LibraryCounts(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if got == nil {
		t.Fatal("got a nil slice, want empty non-nil")
	}
	if len(got) != 0 {
		t.Fatalf("got %d rows, want 0: %+v", len(got), got)
	}
}
