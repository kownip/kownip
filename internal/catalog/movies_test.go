package catalog

import (
	"context"
	"reflect"
	"sort"
	"testing"
	"time"
)

func mustProbedFile(t *testing.T, s *Store, lib Library, m Movie, rel string) VideoFile {
	t.Helper()
	f := mustFile(t, s, lib, m, rel, nil)
	f.ProbedAt = time.UnixMilli(2000)
	if err := s.SaveVideoFile(context.Background(), &f, nil); err != nil {
		t.Fatal(err)
	}
	return f
}

// collectPages follows the keyset cursor until no rows come back.
func collectPages(t *testing.T, s *Store, q MovieQuery) []MovieListing {
	t.Helper()
	var all []MovieListing
	for pages := 0; ; pages++ {
		if pages > 500 {
			t.Fatal("pagination did not terminate")
		}
		page, err := s.ListMoviesPage(context.Background(), q)
		if err != nil {
			t.Fatal(err)
		}
		if len(page) == 0 {
			return all
		}
		all = append(all, page...)
		last := page[len(page)-1]
		q.After = &MovieCursor{SortTitle: last.SortTitle, ID: last.ID}
	}
}

func TestListMoviesPageWalksEveryMovieOnce(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)

	type key struct{ sortTitle, id string }
	var want []key
	add := func(title string) {
		m := mustMovie(t, s, lib, title, 0)
		mustFile(t, s, lib, m, m.ID+".mkv", nil)
		want = append(want, key{m.SortTitle, m.ID})
	}
	// Duplicate sort titles exercise id tie-breaking; quotes and non-ASCII
	// exercise cursor round-tripping.
	for range 6 {
		add(`Le "Fabuleux" Destin d'Amélie`)
	}
	for i := range 8 {
		add([]string{"Alien", "Arrival", "Brazil", "Dune", "Heat", "Up", "Zodiac", "Æon Flux"}[i])
	}
	sort.Slice(want, func(i, j int) bool {
		if want[i].sortTitle != want[j].sortTitle {
			return want[i].sortTitle < want[j].sortTitle
		}
		return want[i].id < want[j].id
	})

	for _, limit := range []int{1, 3, 4, 100} {
		got := collectPages(t, s, MovieQuery{LibraryID: lib.ID, Limit: limit})
		if len(got) != len(want) {
			t.Fatalf("limit %d: got %d movies, want %d", limit, len(got), len(want))
		}
		seen := map[string]bool{}
		for i, l := range got {
			if seen[l.ID] {
				t.Errorf("limit %d: movie %s returned twice", limit, l.ID)
			}
			seen[l.ID] = true
			if l.SortTitle != want[i].sortTitle || l.ID != want[i].id {
				t.Errorf("limit %d: position %d = (%q, %s), want (%q, %s)",
					limit, i, l.SortTitle, l.ID, want[i].sortTitle, want[i].id)
			}
		}
	}

	// A page is capped by Limit, and a cursor past the end returns nothing.
	page, err := s.ListMoviesPage(ctx, MovieQuery{LibraryID: lib.ID, Limit: 3})
	if err != nil || len(page) != 3 {
		t.Fatalf("first page = %d, %v; want 3", len(page), err)
	}
	last := want[len(want)-1]
	past, err := s.ListMoviesPage(ctx, MovieQuery{LibraryID: lib.ID, After: &MovieCursor{SortTitle: last.sortTitle, ID: last.id}, Limit: 3})
	if err != nil || len(past) != 0 {
		t.Errorf("cursor past the end = %d, %v; want none", len(past), err)
	}
	for _, limit := range []int{0, -1} {
		if page, err := s.ListMoviesPage(ctx, MovieQuery{LibraryID: lib.ID, Limit: limit}); err != nil || len(page) != 0 {
			t.Errorf("limit %d = %d, %v; want none", limit, len(page), err)
		}
	}
}

func TestListMoviesPageSearch(t *testing.T) {
	s := newTestStore(t)
	lib := mustLibrary(t, s)
	titles := []string{
		"The Dark Knight", "dark City", "100% Wolf", "1000 Places",
		"foo_bar", "fooXbar", `back\slash`, "100%",
	}
	for _, title := range titles {
		m := mustMovie(t, s, lib, title, 0)
		mustFile(t, s, lib, m, m.ID+".mkv", nil)
	}

	tests := []struct {
		search string
		want   []string
	}{
		{"dark", []string{"The Dark Knight", "dark City"}},
		{"DARK", []string{"The Dark Knight", "dark City"}},
		{"100%", []string{"100% Wolf", "100%"}},
		{"foo_bar", []string{"foo_bar"}},
		{`\`, []string{`back\slash`}},
		{"slash", []string{`back\slash`}},
		{"nothing", nil},
	}
	for _, tc := range tests {
		t.Run(tc.search, func(t *testing.T) {
			got := collectPages(t, s, MovieQuery{LibraryID: lib.ID, Search: tc.search, Limit: 2})
			var gotTitles []string
			for _, l := range got {
				gotTitles = append(gotTitles, l.Title)
			}
			sort.Strings(gotTitles)
			sort.Strings(tc.want)
			if !reflect.DeepEqual(gotTitles, tc.want) {
				t.Errorf("search %q = %v, want %v", tc.search, gotTitles, tc.want)
			}
		})
	}
}

func TestListMoviesPageSkipsMoviesWithoutLiveFiles(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)

	visible := mustMovie(t, s, lib, "Visible", 0)
	mustFile(t, s, lib, visible, "visible.mkv", nil)

	mustMovie(t, s, lib, "No Files", 0)

	gone := mustMovie(t, s, lib, "Gone", 0)
	goneFile := mustFile(t, s, lib, gone, "gone.mkv", nil)
	if err := s.MarkFileRemoved(ctx, goneFile.ID, time.UnixMilli(3000)); err != nil {
		t.Fatal(err)
	}

	mixed := mustMovie(t, s, lib, "Mixed", 0)
	old := mustFile(t, s, lib, mixed, "mixed-old.mkv", nil)
	mustFile(t, s, lib, mixed, "mixed-new.mkv", nil)
	if err := s.MarkFileRemoved(ctx, old.ID, time.UnixMilli(3000)); err != nil {
		t.Fatal(err)
	}

	other := Library{Name: "Other", Kind: KindMovies, RootPath: "/other"}
	if err := s.CreateLibrary(ctx, &other); err != nil {
		t.Fatal(err)
	}
	foreign := mustMovie(t, s, other, "Foreign", 0)
	mustFile(t, s, other, foreign, "foreign.mkv", nil)

	got := collectPages(t, s, MovieQuery{LibraryID: lib.ID, Limit: 1})
	var ids []string
	for _, l := range got {
		ids = append(ids, l.ID)
	}
	sort.Strings(ids)
	want := []string{visible.ID, mixed.ID}
	sort.Strings(want)
	if !reflect.DeepEqual(ids, want) {
		t.Errorf("visible movies = %v, want %v", ids, want)
	}
}

func TestListMoviesPagePlayableAndPoster(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)

	unprobed := mustMovie(t, s, lib, "Unprobed", 0)
	mustFile(t, s, lib, unprobed, "unprobed.mkv", nil)

	probed := mustMovie(t, s, lib, "Probed", 0)
	mustProbedFile(t, s, lib, probed, "probed.mkv")

	poster := mustMovie(t, s, lib, "Poster", 0)
	mustFile(t, s, lib, poster, "poster.mkv", nil)
	if err := s.ReplaceImages(ctx, OwnerMovie, poster.ID, ImagePoster, []Image{{FilePath: "images/poster.jpg"}}); err != nil {
		t.Fatal(err)
	}

	backdropOnly := mustMovie(t, s, lib, "Backdrop Only", 0)
	mustFile(t, s, lib, backdropOnly, "backdrop.mkv", nil)
	if err := s.ReplaceImages(ctx, OwnerMovie, backdropOnly.ID, ImageBackdrop, []Image{{FilePath: "images/backdrop.jpg"}}); err != nil {
		t.Fatal(err)
	}

	probeRemoved := mustMovie(t, s, lib, "Probe Removed", 0)
	dead := mustProbedFile(t, s, lib, probeRemoved, "dead.mkv")
	mustFile(t, s, lib, probeRemoved, "live.mkv", nil)
	if err := s.MarkFileRemoved(ctx, dead.ID, time.UnixMilli(4000)); err != nil {
		t.Fatal(err)
	}

	got := map[string]MovieListing{}
	for _, l := range collectPages(t, s, MovieQuery{LibraryID: lib.ID, Limit: 2}) {
		got[l.Title] = l
	}
	checks := []struct {
		title    string
		playable bool
		poster   bool
	}{
		{"Unprobed", false, false},
		{"Probed", true, false},
		{"Poster", false, true},
		{"Backdrop Only", false, false},
		{"Probe Removed", false, false},
	}
	for _, c := range checks {
		l, ok := got[c.title]
		if !ok {
			t.Errorf("movie %q missing", c.title)
			continue
		}
		if l.Playable != c.playable || l.HasPoster != c.poster {
			t.Errorf("%q = playable %v, poster %v; want %v, %v", c.title, l.Playable, l.HasPoster, c.playable, c.poster)
		}
	}
}

func TestListMovieFiles(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)
	m := mustMovie(t, s, lib, "Dune", 2021)

	if files, err := s.ListMovieFiles(ctx, m.ID); err != nil || len(files) != 0 {
		t.Fatalf("empty = %v, %v", files, err)
	}
	mustFile(t, s, lib, m, "b.mkv", nil)
	mustFile(t, s, lib, m, "a.mkv", nil)
	removed := mustFile(t, s, lib, m, "c.mkv", nil)
	other := mustMovie(t, s, lib, "Other", 0)
	mustFile(t, s, lib, other, "other.mkv", nil)
	if err := s.MarkFileRemoved(ctx, removed.ID, time.UnixMilli(3000)); err != nil {
		t.Fatal(err)
	}

	files, err := s.ListMovieFiles(ctx, m.ID)
	if err != nil {
		t.Fatal(err)
	}
	var rels []string
	for _, f := range files {
		rels = append(rels, f.RelPath)
	}
	if !reflect.DeepEqual(rels, []string{"a.mkv", "b.mkv"}) {
		t.Errorf("live files = %v, want [a.mkv b.mkv]", rels)
	}
	if files, _ := s.ListMovieFiles(ctx, other.ID); len(files) != 1 || files[0].RelPath != "other.mkv" {
		t.Errorf("other movie's files = %+v", files)
	}
}
