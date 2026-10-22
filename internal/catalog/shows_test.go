package catalog

import (
	"context"
	"errors"
	"reflect"
	"sort"
	"testing"
	"time"
)

func mustShowLibrary(t *testing.T, s *Store) Library {
	t.Helper()
	l := Library{Name: "Shows", Kind: KindShows, RootPath: "/media/shows"}
	if err := s.CreateLibrary(context.Background(), &l); err != nil {
		t.Fatal(err)
	}
	return l
}

func mustSeries(t *testing.T, s *Store, lib Library, title string, year int) Series {
	t.Helper()
	ser := Series{LibraryID: lib.ID, Title: title, SortTitle: title, Year: year}
	if err := s.CreateSeries(context.Background(), &ser); err != nil {
		t.Fatal(err)
	}
	return ser
}

func mustSeason(t *testing.T, s *Store, ser Series, number int) Season {
	t.Helper()
	season := Season{SeriesID: ser.ID, Number: number}
	if err := s.CreateSeason(context.Background(), &season); err != nil {
		t.Fatal(err)
	}
	return season
}

func mustEpisode(t *testing.T, s *Store, season Season, number int, title string) Episode {
	t.Helper()
	ep := Episode{SeasonID: season.ID, SeriesID: season.SeriesID, Number: number, Title: title}
	if err := s.SaveEpisode(context.Background(), &ep); err != nil {
		t.Fatal(err)
	}
	return ep
}

func mustEpisodeFile(t *testing.T, s *Store, lib Library, ep Episode, rel string) VideoFile {
	t.Helper()
	f := VideoFile{
		OwnerKind: OwnerEpisode, OwnerID: ep.ID, LibraryID: lib.ID, RelPath: rel,
		Size: 100, MTime: time.UnixMilli(1000), Version: "v1",
	}
	if err := s.SaveVideoFile(context.Background(), &f, nil); err != nil {
		t.Fatal(err)
	}
	return f
}

func TestPurgeRemovedShows(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustShowLibrary(t, s)
	count := func(query string, args ...any) int {
		t.Helper()
		var n int
		if err := s.conn.QueryRowContext(ctx, s.q(query), args...).Scan(&n); err != nil {
			t.Fatal(err)
		}
		return n
	}

	// Agone series: one episode whose file is removed long ago, one later
	// part of a multi-episode file with no video_files row of its own.
	gone := mustSeries(t, s, lib, "Gone", 2000)
	goneSeason := mustSeason(t, s, gone, 1)
	goneEp := mustEpisode(t, s, goneSeason, 1, "Pilot")
	mustEpisode(t, s, goneSeason, 2, "Second part")
	alive := mustSeries(t, s, lib, "Staying", 2001)
	aliveEp := mustEpisode(t, s, mustSeason(t, s, alive, 1), 1, "One")
	mustEpisodeFile(t, s, lib, aliveEp, "staying-1.mkv")

	for _, o := range []struct{ kind, id string }{
		{OwnerEpisode, goneEp.ID},
		{OwnerSeries, gone.ID},
	} {
		if _, err := s.conn.ExecContext(ctx, s.q(
			"INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES (?, ?, 'tmdb', ?)"),
			o.kind, o.id, o.id); err != nil {
			t.Fatal(err)
		}
		if err := s.ReplaceImages(ctx, o.kind, o.id, ImagePoster, []Image{{FilePath: o.id + ".jpg"}}); err != nil {
			t.Fatal(err)
		}
	}
	file := mustEpisodeFile(t, s, lib, goneEp, "gone-1.mkv")
	if err := s.MarkFileRemoved(ctx, file.ID, time.UnixMilli(1000)); err != nil {
		t.Fatal(err)
	}

	n, err := s.PurgeRemoved(ctx, lib.ID, time.UnixMilli(9000))
	if err != nil || n != 1 {
		t.Fatalf("PurgeRemoved = %d, %v; want 1", n, err)
	}
	for _, tc := range []struct {
		table   string
		want    int
		wantMsg string
	}{
		{"episodes", 1, "episodes left = %d, want the live one"},
		{"seasons", 1, "seasons left = %d, want the live one"},
		{"series", 1, "series left = %d, want the live one"},
		{"external_ids", 0, "external_ids left = %d, want none of the purged chain"},
		{"images", 0, "images left = %d, want none of the purged chain"},
	} {
		if got := count("SELECT COUNT(*) FROM " + tc.table); got != tc.want {
			t.Errorf(tc.wantMsg, got)
		}
	}
	if _, err := s.GetEpisode(ctx, aliveEp.ID); err != nil {
		t.Errorf("the live episode was swept: %v", err)
	}
}

func TestPurgeRemovedEpisodeWatchProgress(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustShowLibrary(t, s)
	ser := mustSeries(t, s, lib, "Progress", 2020)
	season := mustSeason(t, s, ser, 1)
	purgedEp := mustEpisode(t, s, season, 1, "One")
	liveEp := mustEpisode(t, s, season, 2, "Two")
	purgedFile := mustEpisodeFile(t, s, lib, purgedEp, "progress-1.mkv")
	mustEpisodeFile(t, s, lib, liveEp, "progress-2.mkv")

	for _, ep := range []Episode{purgedEp, liveEp} {
		if _, err := s.conn.ExecContext(ctx, s.q(`INSERT INTO watch_progress
			(user_id, owner_kind, owner_id, position_ms, duration_ms, watched, updated_at)
			VALUES ('local', 'episode', ?, 1000, 5000, FALSE, 1)`), ep.ID); err != nil {
			t.Fatal(err)
		}
	}
	if err := s.MarkFileRemoved(ctx, purgedFile.ID, time.UnixMilli(1000)); err != nil {
		t.Fatal(err)
	}

	n, err := s.PurgeRemoved(ctx, lib.ID, time.UnixMilli(9000))
	if err != nil || n != 1 {
		t.Fatalf("PurgeRemoved = %d, %v; want 1", n, err)
	}
	count := func(id string) int {
		t.Helper()
		var got int
		if err := s.conn.QueryRowContext(ctx, s.q(
			"SELECT COUNT(*) FROM watch_progress WHERE owner_kind = ? AND owner_id = ?"),
			OwnerEpisode, id).Scan(&got); err != nil {
			t.Fatal(err)
		}
		return got
	}
	if got := count(purgedEp.ID); got != 0 {
		t.Errorf("watch progress of purged episode = %d, want 0", got)
	}
	if got := count(liveEp.ID); got != 1 {
		t.Errorf("watch progress of live episode = %d, want 1", got)
	}
}

func TestPurgeRemovedKeepsLiveSeriesRefs(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustShowLibrary(t, s)
	ser := mustSeries(t, s, lib, "Kept", 2020)
	season := mustSeason(t, s, ser, 1)
	purgedEp := mustEpisode(t, s, season, 1, "One")
	liveEp := mustEpisode(t, s, season, 2, "Two")
	purgedFile := mustEpisodeFile(t, s, lib, purgedEp, "kept-1.mkv")
	mustEpisodeFile(t, s, lib, liveEp, "kept-2.mkv")

	// The whole chain carries metadata; only the purged episode loses its own.
	for _, o := range []struct{ kind, id string }{
		{OwnerSeries, ser.ID},
		{OwnerSeason, season.ID},
		{OwnerEpisode, purgedEp.ID},
	} {
		if err := s.SetExternalID(ctx, o.kind, o.id, "tmdb", o.id); err != nil {
			t.Fatal(err)
		}
		if err := s.ReplaceImages(ctx, o.kind, o.id, ImagePoster, []Image{{FilePath: o.id + ".jpg"}}); err != nil {
			t.Fatal(err)
		}
	}
	if err := s.MarkFileRemoved(ctx, purgedFile.ID, time.UnixMilli(1000)); err != nil {
		t.Fatal(err)
	}

	n, err := s.PurgeRemoved(ctx, lib.ID, time.UnixMilli(9000))
	if err != nil || n != 1 {
		t.Fatalf("PurgeRemoved = %d, %v; want 1", n, err)
	}
	if _, err := s.GetSeries(ctx, ser.ID); err != nil {
		t.Errorf("the live series was swept: %v", err)
	}
	if _, err := s.GetSeason(ctx, season.ID); err != nil {
		t.Errorf("the live season was swept: %v", err)
	}
	if _, err := s.GetEpisode(ctx, liveEp.ID); err != nil {
		t.Errorf("the live episode was swept: %v", err)
	}
	for _, o := range []struct{ kind, id string }{
		{OwnerSeries, ser.ID},
		{OwnerSeason, season.ID},
	} {
		ids, err := s.ExternalIDs(ctx, o.kind, o.id)
		if err != nil {
			t.Fatal(err)
		}
		if ids["tmdb"] != o.id {
			t.Errorf("%s external ids = %v, want tmdb %q kept", o.kind, ids, o.id)
		}
		imgs, err := s.ListImages(ctx, o.kind, o.id)
		if err != nil {
			t.Fatal(err)
		}
		if len(imgs) != 1 {
			t.Errorf("%s images = %d, want the live poster", o.kind, len(imgs))
		}
	}
	if _, err := s.GetEpisode(ctx, purgedEp.ID); !errors.Is(err, ErrNotFound) {
		t.Errorf("the purged episode still exists: %v", err)
	}
	if ids, err := s.ExternalIDs(ctx, OwnerEpisode, purgedEp.ID); err != nil || len(ids) != 0 {
		t.Errorf("purged episode external ids = %v, %v; want none", ids, err)
	}
	if imgs, err := s.ListImages(ctx, OwnerEpisode, purgedEp.ID); err != nil || len(imgs) != 0 {
		t.Errorf("purged episode images = %d, %v; want none", len(imgs), err)
	}
}

func TestSeriesRoundTrip(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustShowLibrary(t, s)

	ser := Series{
		LibraryID: lib.ID, Title: "The Wire", SortTitle: "wire", Year: 2002,
		OriginalTitle: "The Wire", OriginalLanguage: "en", FirstAirDate: "2002-06-02",
		Status: "Ended", Overview: "Baltimore.", Tagline: "Listen carefully.",
		Homepage: "https://example.com", ContentRating: "TV-MA", Adult: false,
		Ratings:      []byte(`[{"source":"tmdb","value":8.6}]`),
		Genres:       []string{"Drama"},
		Keywords:     []string{"police"},
		Networks:     []string{"HBO"},
		LockedFields: []string{"title"},
	}
	if err := s.CreateSeries(ctx, &ser); err != nil {
		t.Fatal(err)
	}
	if ser.ID == "" || ser.AddedAt.IsZero() || ser.MatchStatus != MatchUnmatched {
		t.Fatalf("CreateSeries did not fill defaults: %+v", ser)
	}

	got, err := s.GetSeries(ctx, ser.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.Title != "The Wire" || got.SortTitle != "wire" || got.Year != 2002 || got.FirstAirDate != "2002-06-02" {
		t.Errorf("GetSeries = %+v", got)
	}
	if !reflect.DeepEqual(got.Genres, []string{"Drama"}) || !reflect.DeepEqual(got.Networks, []string{"HBO"}) {
		t.Errorf("lists = %+v", got)
	}
	if !reflect.DeepEqual(got.LockedFields, []string{"title"}) {
		t.Errorf("LockedFields = %v", got.LockedFields)
	}
	if string(got.Ratings) != `[{"source":"tmdb","value":8.6}]` {
		t.Errorf("Ratings = %s", got.Ratings)
	}

	if _, err := s.GetSeries(ctx, "nope"); !errors.Is(err, ErrNotFound) {
		t.Errorf("unknown series err = %v, want ErrNotFound", err)
	}

	// FindSeries is case-insensitive and distinguishes an unknown year.
	other := mustSeries(t, s, lib, "The Wire", 0)
	if got, err := s.FindSeries(ctx, lib.ID, "the wire", 0); err != nil || got.ID != other.ID {
		t.Errorf("FindSeries without year = %+v, %v; want %s", got, err, other.ID)
	}
	if got, err := s.FindSeries(ctx, lib.ID, "THE WIRE", 2002); err != nil || got.ID != ser.ID {
		t.Errorf("FindSeries with year = %+v, %v; want %s", got, err, ser.ID)
	}
	if _, err := s.FindSeries(ctx, lib.ID, "The Wire", 1999); !errors.Is(err, ErrNotFound) {
		t.Errorf("FindSeries unknown year err = %v, want ErrNotFound", err)
	}

	if list, err := s.ListSeries(ctx, lib.ID); err != nil || len(list) != 2 {
		t.Errorf("ListSeries = %+v, %v; want 2", list, err)
	}
}

func collectSeriesPages(t *testing.T, s *Store, q SeriesQuery) []SeriesListing {
	t.Helper()
	var all []SeriesListing
	for pages := 0; ; pages++ {
		if pages > 500 {
			t.Fatal("pagination did not terminate")
		}
		page, err := s.ListSeriesPage(context.Background(), q)
		if err != nil {
			t.Fatal(err)
		}
		if len(page) == 0 {
			return all
		}
		all = append(all, page...)
		last := page[len(page)-1]
		q.After = &SeriesCursor{SortTitle: last.SortTitle, ID: last.ID}
	}
}

func TestListSeriesPageWalksEverySeriesOnce(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustShowLibrary(t, s)

	type key struct{ sortTitle, id string }
	var want []key
	add := func(title string) {
		ser := mustSeries(t, s, lib, title, 0)
		season := mustSeason(t, s, ser, 1)
		ep := mustEpisode(t, s, season, 1, "Pilot")
		mustEpisodeFile(t, s, lib, ep, ser.ID+".mkv")
		want = append(want, key{ser.SortTitle, ser.ID})
	}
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
		got := collectSeriesPages(t, s, SeriesQuery{LibraryID: lib.ID, Limit: limit})
		if len(got) != len(want) {
			t.Fatalf("limit %d: got %d series, want %d", limit, len(got), len(want))
		}
		seen := map[string]bool{}
		for i, l := range got {
			if seen[l.ID] {
				t.Errorf("limit %d: series %s returned twice", limit, l.ID)
			}
			seen[l.ID] = true
			if l.SortTitle != want[i].sortTitle || l.ID != want[i].id {
				t.Errorf("limit %d: position %d = (%q, %s), want (%q, %s)",
					limit, i, l.SortTitle, l.ID, want[i].sortTitle, want[i].id)
			}
		}
	}

	page, err := s.ListSeriesPage(ctx, SeriesQuery{LibraryID: lib.ID, Limit: 3})
	if err != nil || len(page) != 3 {
		t.Fatalf("first page = %d, %v; want 3", len(page), err)
	}
	last := want[len(want)-1]
	past, err := s.ListSeriesPage(ctx, SeriesQuery{LibraryID: lib.ID, After: &SeriesCursor{SortTitle: last.sortTitle, ID: last.id}, Limit: 3})
	if err != nil || len(past) != 0 {
		t.Errorf("cursor past the end = %d, %v; want none", len(past), err)
	}
	for _, limit := range []int{0, -1} {
		if page, err := s.ListSeriesPage(ctx, SeriesQuery{LibraryID: lib.ID, Limit: limit}); err != nil || len(page) != 0 {
			t.Errorf("limit %d = %d, %v; want none", limit, len(page), err)
		}
	}
}

func TestListSeriesPageFilters(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustShowLibrary(t, s)

	visible := mustSeries(t, s, lib, "Visible", 0)
	visibleSeason := mustSeason(t, s, visible, 1)
	visibleEp := mustEpisode(t, s, visibleSeason, 1, "Pilot")
	mustEpisodeFile(t, s, lib, visibleEp, "visible.mkv")

	mustSeries(t, s, lib, "No Files", 0)

	gone := mustSeries(t, s, lib, "Gone", 0)
	goneSeason := mustSeason(t, s, gone, 1)
	goneEp := mustEpisode(t, s, goneSeason, 1, "Pilot")
	goneFile := mustEpisodeFile(t, s, lib, goneEp, "gone.mkv")
	if err := s.MarkFileRemoved(ctx, goneFile.ID, time.UnixMilli(3000)); err != nil {
		t.Fatal(err)
	}

	mixed := mustSeries(t, s, lib, "Mixed", 0)
	mixedSeason := mustSeason(t, s, mixed, 1)
	mixedEp := mustEpisode(t, s, mixedSeason, 1, "Pilot")
	old := mustEpisodeFile(t, s, lib, mixedEp, "mixed-old.mkv")
	mustEpisodeFile(t, s, lib, mixedEp, "mixed-new.mkv")
	if err := s.MarkFileRemoved(ctx, old.ID, time.UnixMilli(3000)); err != nil {
		t.Fatal(err)
	}

	probed := mustSeries(t, s, lib, "Probed", 0)
	probedSeason := mustSeason(t, s, probed, 1)
	probedEp := mustEpisode(t, s, probedSeason, 1, "Pilot")
	probedFile := mustEpisodeFile(t, s, lib, probedEp, "probed.mkv")
	probedFile.ProbedAt = time.UnixMilli(2000)
	if err := s.SaveVideoFile(ctx, &probedFile, nil); err != nil {
		t.Fatal(err)
	}

	poster := mustSeries(t, s, lib, "Poster", 0)
	posterSeason := mustSeason(t, s, poster, 1)
	posterEp := mustEpisode(t, s, posterSeason, 1, "Pilot")
	mustEpisodeFile(t, s, lib, posterEp, "poster.mkv")
	if err := s.ReplaceImages(ctx, OwnerSeries, poster.ID, ImagePoster, []Image{{FilePath: "images/poster.jpg"}}); err != nil {
		t.Fatal(err)
	}

	other := Library{Name: "Other", Kind: KindShows, RootPath: "/other"}
	if err := s.CreateLibrary(ctx, &other); err != nil {
		t.Fatal(err)
	}
	foreign := mustSeries(t, s, other, "Foreign", 0)
	foreignSeason := mustSeason(t, s, foreign, 1)
	foreignEp := mustEpisode(t, s, foreignSeason, 1, "Pilot")
	mustEpisodeFile(t, s, other, foreignEp, "foreign.mkv")

	got := map[string]SeriesListing{}
	for _, l := range collectSeriesPages(t, s, SeriesQuery{LibraryID: lib.ID, Limit: 2}) {
		got[l.Title] = l
	}
	checks := []struct {
		title    string
		playable bool
		poster   bool
	}{
		{"Visible", false, false},
		{"Mixed", false, false},
		{"Probed", true, false},
		{"Poster", false, true},
	}
	if len(got) != len(checks) {
		t.Errorf("got %d series, want %d: %+v", len(got), len(checks), got)
	}
	for _, c := range checks {
		l, ok := got[c.title]
		if !ok {
			t.Errorf("series %q missing", c.title)
			continue
		}
		if l.Playable != c.playable || l.HasPoster != c.poster {
			t.Errorf("%q = playable %v, poster %v; want %v, %v", c.title, l.Playable, l.HasPoster, c.playable, c.poster)
		}
	}
	for _, title := range []string{"No Files", "Gone"} {
		if _, ok := got[title]; ok {
			t.Errorf("series %q without a live file is listed", title)
		}
	}
	if _, ok := got["Foreign"]; ok {
		t.Error("series from another library is listed")
	}

	search := collectSeriesPages(t, s, SeriesQuery{LibraryID: lib.ID, Search: "pro", Limit: 10})
	if len(search) != 1 || search[0].Title != "Probed" {
		t.Errorf("search = %+v, want only Probed", search)
	}
}

func TestSeasonsAndEpisodes(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustShowLibrary(t, s)
	ser := mustSeries(t, s, lib, "The Wire", 2002)

	second := mustSeason(t, s, ser, 2)
	first := mustSeason(t, s, ser, 1)
	if second.ID == "" || second.AddedAt.IsZero() {
		t.Fatalf("CreateSeason did not fill defaults: %+v", second)
	}
	if dup := (Season{SeriesID: ser.ID, Number: 1}); s.CreateSeason(ctx, &dup) == nil {
		t.Error("created two seasons with the same number")
	}

	seasons, err := s.ListSeasons(ctx, ser.ID)
	if err != nil || len(seasons) != 2 || seasons[0].Number != 1 || seasons[1].Number != 2 {
		t.Fatalf("ListSeasons = %+v, %v", seasons, err)
	}
	if got, err := s.GetSeason(ctx, first.ID); err != nil || got.Number != 1 {
		t.Errorf("GetSeason = %+v, %v", got, err)
	}
	if got, err := s.FindSeason(ctx, ser.ID, 2); err != nil || got.ID != second.ID {
		t.Errorf("FindSeason = %+v, %v", got, err)
	}
	for _, tc := range []struct {
		name string
		err  error
	}{
		{"unknown season", func() error { _, err := s.FindSeason(ctx, ser.ID, 9); return err }()},
		{"unknown season id", func() error { _, err := s.GetSeason(ctx, "nope"); return err }()},
	} {
		if !errors.Is(tc.err, ErrNotFound) {
			t.Errorf("%s err = %v, want ErrNotFound", tc.name, tc.err)
		}
	}

	// Episodes may arrive out of order; absolute numbers and the provider fields
	// round-trip, and an empty absolute number reads back as 0.
	mustEpisode(t, s, first, 2, "The Detail")
	ep := Episode{
		SeasonID: first.ID, SeriesID: ser.ID, Number: 1, AbsoluteNumber: 11,
		Title: "The Target", Overview: "Pilot.", AirDate: "2002-06-02", RuntimeS: 3540,
		LockedFields: []string{"title"},
	}
	if err := s.SaveEpisode(ctx, &ep); err != nil {
		t.Fatal(err)
	}
	if ep.ID == "" || ep.AddedAt.IsZero() || ep.MatchStatus != MatchUnmatched {
		t.Fatalf("SaveEpisode did not fill defaults: %+v", ep)
	}
	if dup := (Episode{SeasonID: first.ID, SeriesID: ser.ID, Number: 1, Title: "Dup"}); s.SaveEpisode(ctx, &dup) == nil {
		t.Error("created two episodes with the same number in a season")
	}

	got, err := s.GetEpisode(ctx, ep.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.Title != "The Target" || got.AbsoluteNumber != 11 || got.RuntimeS != 3540 || got.AirDate != "2002-06-02" {
		t.Errorf("GetEpisode = %+v", got)
	}
	if !reflect.DeepEqual(got.LockedFields, []string{"title"}) {
		t.Errorf("LockedFields = %v", got.LockedFields)
	}
	zero, err := s.FindEpisode(ctx, first.ID, 2)
	if err != nil || zero.AbsoluteNumber != 0 {
		t.Errorf("FindEpisode = %+v, %v", zero, err)
	}
	episodes, err := s.ListEpisodes(ctx, first.ID)
	if err != nil || len(episodes) != 2 || episodes[0].Number != 1 || episodes[1].Number != 2 {
		t.Fatalf("ListEpisodes = %+v, %v", episodes, err)
	}
	if _, err := s.FindEpisode(ctx, first.ID, 9); !errors.Is(err, ErrNotFound) {
		t.Errorf("FindEpisode unknown err = %v, want ErrNotFound", err)
	}
	if _, err := s.GetEpisode(ctx, "nope"); !errors.Is(err, ErrNotFound) {
		t.Errorf("GetEpisode unknown err = %v, want ErrNotFound", err)
	}

	// Updating keeps the id and the added timestamp.
	ep.Title, ep.MatchStatus = "The Target (updated)", MatchMatched
	if err := s.SaveEpisode(ctx, &ep); err != nil {
		t.Fatal(err)
	}
	updated, err := s.GetEpisode(ctx, ep.ID)
	if err != nil || updated.Title != "The Target (updated)" || updated.MatchStatus != MatchMatched {
		t.Errorf("updated episode = %+v, %v", updated, err)
	}
	ghost := Episode{ID: "nope", SeasonID: first.ID, SeriesID: ser.ID, Number: 7, Title: "Ghost"}
	if err := s.SaveEpisode(ctx, &ghost); !errors.Is(err, ErrNotFound) {
		t.Errorf("update of unknown episode err = %v, want ErrNotFound", err)
	}

	bad := Episode{SeasonID: "nope", SeriesID: ser.ID, Number: 1, Title: "Bad"}
	if err := s.SaveEpisode(ctx, &bad); err == nil {
		t.Error("saved an episode in an unknown season")
	}
}

func TestApplySeriesAndEpisodeMetadata(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustShowLibrary(t, s)
	ser := mustSeries(t, s, lib, "The Wire", 2002)
	season := mustSeason(t, s, ser, 1)
	ep := mustEpisode(t, s, season, 1, "Pilot")

	if err := s.SetSeriesLockedFields(ctx, ser.ID, []string{"title"}); err != nil {
		t.Fatal(err)
	}
	if err := s.ApplySeriesMetadata(ctx, ser.ID, SeriesUpdate{
		Title: "Wrong", SortTitle: "wrong", Year: 2002, Overview: "Baltimore.", MatchStatus: MatchMatched,
	}); err != nil {
		t.Fatal(err)
	}
	got, err := s.GetSeries(ctx, ser.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.Title != "The Wire" || got.SortTitle != "wrong" || got.Overview != "Baltimore." {
		t.Errorf("ApplySeriesMetadata = %+v", got)
	}
	if got.MatchStatus != MatchMatched || got.MetadataUpdatedAt.IsZero() {
		t.Errorf("status/meta = %q, %v", got.MatchStatus, got.MetadataUpdatedAt)
	}
	if err := s.ApplySeriesMetadata(ctx, "nope", SeriesUpdate{Title: "X"}); !errors.Is(err, ErrNotFound) {
		t.Errorf("unknown series err = %v, want ErrNotFound", err)
	}
	if err := s.SetSeriesMatchStatus(ctx, ser.ID, "bogus"); err == nil {
		t.Error("accepted an invalid series match status")
	}

	if err := s.SetEpisodeLockedFields(ctx, ep.ID, []string{"overview"}); err != nil {
		t.Fatal(err)
	}
	if err := s.ApplyEpisodeMetadata(ctx, ep.ID, EpisodeUpdate{
		AbsoluteNumber: 11, Title: "The Target", Overview: "Wrong", RuntimeS: 3540, MatchStatus: MatchMatched,
	}); err != nil {
		t.Fatal(err)
	}
	gotEp, err := s.GetEpisode(ctx, ep.ID)
	if err != nil {
		t.Fatal(err)
	}
	if gotEp.Title != "The Target" || gotEp.Overview != "" || gotEp.AbsoluteNumber != 11 || gotEp.RuntimeS != 3540 {
		t.Errorf("ApplyEpisodeMetadata = %+v", gotEp)
	}
	if gotEp.MatchStatus != MatchMatched || gotEp.MetadataUpdatedAt.IsZero() {
		t.Errorf("episode status/meta = %q, %v", gotEp.MatchStatus, gotEp.MetadataUpdatedAt)
	}
	if err := s.ApplyEpisodeMetadata(ctx, "nope", EpisodeUpdate{Title: "X"}); !errors.Is(err, ErrNotFound) {
		t.Errorf("unknown episode err = %v, want ErrNotFound", err)
	}
	if err := s.SetEpisodeMatchStatus(ctx, ep.ID, "bogus"); err == nil {
		t.Error("accepted an invalid episode match status")
	}
}

func TestListEpisodeFiles(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustShowLibrary(t, s)
	ser := mustSeries(t, s, lib, "The Wire", 2002)
	season := mustSeason(t, s, ser, 1)
	ep := mustEpisode(t, s, season, 1, "Pilot")
	other := mustEpisode(t, s, season, 2, "The Detail")

	if files, err := s.ListEpisodeFiles(ctx, ep.ID); err != nil || len(files) != 0 {
		t.Fatalf("empty = %v, %v", files, err)
	}
	mustEpisodeFile(t, s, lib, ep, "b.mkv")
	mustEpisodeFile(t, s, lib, ep, "a.mkv")
	removed := mustEpisodeFile(t, s, lib, ep, "c.mkv")
	mustEpisodeFile(t, s, lib, other, "other.mkv")
	if err := s.MarkFileRemoved(ctx, removed.ID, time.UnixMilli(3000)); err != nil {
		t.Fatal(err)
	}

	files, err := s.ListEpisodeFiles(ctx, ep.ID)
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
	if files, _ := s.ListEpisodeFiles(ctx, other.ID); len(files) != 1 || files[0].RelPath != "other.mkv" {
		t.Errorf("other episode's files = %+v", files)
	}
}

func TestSeriesProviderData(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustShowLibrary(t, s)
	ser := mustSeries(t, s, lib, "The Wire", 2002)

	if _, _, err := s.SeriesProviderData(ctx, ser.ID, "tmdb"); !errors.Is(err, ErrNotFound) {
		t.Errorf("missing provider data err = %v, want ErrNotFound", err)
	}
	at := time.UnixMilli(1000)
	if err := s.SaveSeriesProviderData(ctx, ser.ID, "tmdb", at, []byte(`{"id":1}`)); err != nil {
		t.Fatal(err)
	}
	payload, got, err := s.SeriesProviderData(ctx, ser.ID, "tmdb")
	if err != nil {
		t.Fatal(err)
	}
	if string(payload) != `{"id":1}` || !got.Equal(at) {
		t.Errorf("SeriesProviderData = %s, %v; want payload at %v", payload, got, at)
	}

	at = time.UnixMilli(2000)
	if err := s.SaveSeriesProviderData(ctx, ser.ID, "tmdb", at, []byte(`{"id":2}`)); err != nil {
		t.Fatal(err)
	}
	if payload, got, _ := s.SeriesProviderData(ctx, ser.ID, "tmdb"); string(payload) != `{"id":2}` || !got.Equal(at) {
		t.Errorf("upsert = %s, %v; want payload at %v", payload, got, at)
	}
}

func TestShowCascade(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustShowLibrary(t, s)
	ser := mustSeries(t, s, lib, "The Wire", 2002)
	season := mustSeason(t, s, ser, 1)
	ep := mustEpisode(t, s, season, 1, "Pilot")
	mustEpisodeFile(t, s, lib, ep, "s01e01.mkv")
	if err := s.SaveSeriesProviderData(ctx, ser.ID, "tmdb", time.UnixMilli(1), []byte(`{}`)); err != nil {
		t.Fatal(err)
	}
	count := func(query string, args ...any) int {
		t.Helper()
		var n int
		if err := s.conn.QueryRowContext(ctx, s.q(query), args...).Scan(&n); err != nil {
			t.Fatal(err)
		}
		return n
	}

	// Deleting the series cascades its seasons, episodes and provider data.
	if _, err := s.conn.ExecContext(ctx, s.q("DELETE FROM series WHERE id = ?"), ser.ID); err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		table string
		want  int
	}{
		{"seasons", 0},
		{"episodes", 0},
		{"series_provider_data", 0},
	} {
		if got := count("SELECT COUNT(*) FROM "+tc.table+" WHERE series_id = ?", ser.ID); got != tc.want {
			t.Errorf("%s rows after series delete = %d, want %d", tc.table, got, tc.want)
		}
	}
	// video_files has no foreign key to its owner, matching movies, so the file
	// row survives until the scanner purges it.
	if got := count("SELECT COUNT(*) FROM video_files WHERE owner_kind = ? AND owner_id = ?", OwnerEpisode, ep.ID); got != 1 {
		t.Errorf("episode file rows after series delete = %d, want 1", got)
	}

	// Deleting a library cascades its series.
	ser2 := mustSeries(t, s, lib, "Deadwood", 2004)
	mustSeason(t, s, ser2, 1)
	if _, err := s.conn.ExecContext(ctx, s.q("DELETE FROM libraries WHERE id = ?"), lib.ID); err != nil {
		t.Fatal(err)
	}
	if got := count("SELECT COUNT(*) FROM series WHERE id = ?", ser2.ID); got != 0 {
		t.Errorf("series after library delete = %d, want 0", got)
	}
}
