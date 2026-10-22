package catalog

import (
	"context"
	"errors"
	"slices"
	"testing"
	"time"
)

func TestDeleteLibrary(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	count := func(query string, args ...any) int {
		t.Helper()
		var n int
		if err := s.conn.QueryRowContext(ctx, s.q(query), args...).Scan(&n); err != nil {
			t.Fatal(err)
		}
		return n
	}

	type fixture struct {
		library Library
		movies  []Movie
		files   []VideoFile
	}
	populate := func(title string) fixture {
		t.Helper()
		lib := mustLibrary(t, s)
		lib.Name = title
		var f fixture
		f.library = lib
		for i := range 2 {
			m := mustMovie(t, s, lib, title+" "+string(rune('A'+i)), 2000+i)
			if err := s.SetExternalID(ctx, OwnerMovie, m.ID, "tmdb", m.ID); err != nil {
				t.Fatal(err)
			}
			if err := s.SaveProviderData(ctx, m.ID, "tmdb", time.UnixMilli(1), []byte(`{}`)); err != nil {
				t.Fatal(err)
			}
			if err := s.ReplaceImages(ctx, OwnerMovie, m.ID, ImagePoster,
				[]Image{{FilePath: title + "/poster-" + m.ID + ".jpg"}}); err != nil {
				t.Fatal(err)
			}
			if _, err := s.conn.ExecContext(ctx, s.q(`INSERT INTO watch_progress
				(user_id, owner_kind, owner_id, position_ms, duration_ms, watched, updated_at)
				VALUES ('local', 'movie', ?, 1000, 5000, FALSE, 1)`), m.ID); err != nil {
				t.Fatal(err)
			}
			file := mustFile(t, s, lib, m, title+"-"+m.ID+".mkv",
				[]Track{{Type: "audio", Number: 1, Codec: "aac"}})
			f.movies = append(f.movies, m)
			f.files = append(f.files, file)
		}
		return f
	}

	doomed := populate("Doomed")
	kept := populate("Kept")

	deleted, err := s.DeleteLibrary(ctx, doomed.library.ID)
	if err != nil {
		t.Fatalf("DeleteLibrary: %v", err)
	}
	wantFiles := []string{doomed.files[0].ID, doomed.files[1].ID}
	slices.Sort(deleted.FileIDs)
	slices.Sort(wantFiles)
	if !slices.Equal(deleted.FileIDs, wantFiles) {
		t.Errorf("FileIDs = %v, want %v", deleted.FileIDs, wantFiles)
	}
	if len(deleted.ImagePaths) != 2 {
		t.Errorf("ImagePaths = %v, want the two image paths", deleted.ImagePaths)
	}

	if _, err := s.GetLibrary(ctx, doomed.library.ID); !errors.Is(err, ErrNotFound) {
		t.Errorf("deleted library err = %v, want ErrNotFound", err)
	}
	if got := count("SELECT COUNT(*) FROM movies WHERE library_id = ?", doomed.library.ID); got != 0 {
		t.Errorf("movies of deleted library = %d, want 0", got)
	}
	if got := count("SELECT COUNT(*) FROM video_files WHERE library_id = ?", doomed.library.ID); got != 0 {
		t.Errorf("video files of deleted library = %d, want 0", got)
	}
	for _, m := range doomed.movies {
		if got := count("SELECT COUNT(*) FROM external_ids WHERE owner_id = ?", m.ID); got != 0 {
			t.Errorf("external ids of deleted movie = %d, want 0", got)
		}
		if got := count("SELECT COUNT(*) FROM images WHERE owner_id = ?", m.ID); got != 0 {
			t.Errorf("images of deleted movie = %d, want 0", got)
		}
		if got := count("SELECT COUNT(*) FROM movie_provider_data WHERE movie_id = ?", m.ID); got != 0 {
			t.Errorf("provider data of deleted movie = %d, want 0", got)
		}
		if got := count("SELECT COUNT(*) FROM watch_progress WHERE owner_id = ?", m.ID); got != 0 {
			t.Errorf("watch progress of deleted movie = %d, want 0", got)
		}
	}
	if got := count("SELECT COUNT(*) FROM tracks"); got != 2 {
		t.Errorf("tracks left = %d, want the second library's 2", got)
	}

	// The other library and everything below it is untouched.
	if _, err := s.GetLibrary(ctx, kept.library.ID); err != nil {
		t.Fatalf("kept library vanished: %v", err)
	}
	if got := count("SELECT COUNT(*) FROM movies WHERE library_id = ?", kept.library.ID); got != 2 {
		t.Errorf("movies of kept library = %d, want 2", got)
	}
	if got := count("SELECT COUNT(*) FROM video_files WHERE library_id = ?", kept.library.ID); got != 2 {
		t.Errorf("video files of kept library = %d, want 2", got)
	}
	for _, m := range kept.movies {
		if got := count("SELECT COUNT(*) FROM external_ids WHERE owner_id = ?", m.ID); got != 1 {
			t.Errorf("external ids of kept movie = %d, want 1", got)
		}
		if got := count("SELECT COUNT(*) FROM images WHERE owner_id = ?", m.ID); got != 1 {
			t.Errorf("images of kept movie = %d, want 1", got)
		}
		if got := count("SELECT COUNT(*) FROM movie_provider_data WHERE movie_id = ?", m.ID); got != 1 {
			t.Errorf("provider data of kept movie = %d, want 1", got)
		}
		if got := count("SELECT COUNT(*) FROM watch_progress WHERE owner_id = ?", m.ID); got != 1 {
			t.Errorf("watch progress of kept movie = %d, want 1", got)
		}
	}

	// An unknown library changes nothing.
	if _, err := s.DeleteLibrary(ctx, "nope"); !errors.Is(err, ErrNotFound) {
		t.Errorf("DeleteLibrary(unknown) err = %v, want ErrNotFound", err)
	}
	if got := count("SELECT COUNT(*) FROM libraries"); got != 1 {
		t.Errorf("libraries after unknown delete = %d, want 1", got)
	}
	if got := count("SELECT COUNT(*) FROM movies"); got != 2 {
		t.Errorf("movies after unknown delete = %d, want 2", got)
	}
	if got := count("SELECT COUNT(*) FROM video_files"); got != 2 {
		t.Errorf("video files after unknown delete = %d, want 2", got)
	}
}

func TestDeleteLibraryShows(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	count := func(query string, args ...any) int {
		t.Helper()
		var n int
		if err := s.conn.QueryRowContext(ctx, s.q(query), args...).Scan(&n); err != nil {
			t.Fatal(err)
		}
		return n
	}

	type fixture struct {
		library Library
		series  Series
		season  Season
		episode Episode
	}
	populate := func(name, root string) fixture {
		t.Helper()
		lib := Library{Name: name, Kind: KindShows, RootPath: root}
		if err := s.CreateLibrary(ctx, &lib); err != nil {
			t.Fatal(err)
		}
		ser := mustSeries(t, s, lib, name, 2000)
		season := mustSeason(t, s, ser, 1)
		ep := mustEpisode(t, s, season, 1, "Pilot")
		for _, o := range []struct{ kind, id string }{
			{OwnerSeries, ser.ID},
			{OwnerSeason, season.ID},
			{OwnerEpisode, ep.ID},
		} {
			if err := s.SetExternalID(ctx, o.kind, o.id, "tmdb", o.id); err != nil {
				t.Fatal(err)
			}
			if err := s.ReplaceImages(ctx, o.kind, o.id, ImagePoster,
				[]Image{{FilePath: name + "/" + o.id + ".jpg"}}); err != nil {
				t.Fatal(err)
			}
		}
		if _, err := s.conn.ExecContext(ctx, s.q(`INSERT INTO watch_progress
			(user_id, owner_kind, owner_id, position_ms, duration_ms, watched, updated_at)
			VALUES ('local', 'episode', ?, 1000, 5000, FALSE, 1)`), ep.ID); err != nil {
			t.Fatal(err)
		}
		return fixture{library: lib, series: ser, season: season, episode: ep}
	}

	doomed := populate("Doomed", "/media/doomed-shows")
	kept := populate("Kept", "/media/kept-shows")

	deleted, err := s.DeleteLibrary(ctx, doomed.library.ID)
	if err != nil {
		t.Fatalf("DeleteLibrary: %v", err)
	}
	wantPaths := []string{
		"Doomed/" + doomed.series.ID + ".jpg",
		"Doomed/" + doomed.season.ID + ".jpg",
		"Doomed/" + doomed.episode.ID + ".jpg",
	}
	slices.Sort(deleted.ImagePaths)
	slices.Sort(wantPaths)
	if !slices.Equal(deleted.ImagePaths, wantPaths) {
		t.Errorf("ImagePaths = %v, want %v", deleted.ImagePaths, wantPaths)
	}
	if got := count("SELECT COUNT(*) FROM series WHERE id = ?", doomed.series.ID); got != 0 {
		t.Errorf("series of deleted library = %d, want 0", got)
	}
	if got := count("SELECT COUNT(*) FROM seasons WHERE id = ?", doomed.season.ID); got != 0 {
		t.Errorf("seasons of deleted library = %d, want 0", got)
	}
	if got := count("SELECT COUNT(*) FROM episodes WHERE id = ?", doomed.episode.ID); got != 0 {
		t.Errorf("episodes of deleted library = %d, want 0", got)
	}
	for _, o := range []struct{ kind, id string }{
		{OwnerSeries, doomed.series.ID},
		{OwnerSeason, doomed.season.ID},
		{OwnerEpisode, doomed.episode.ID},
	} {
		if got := count("SELECT COUNT(*) FROM external_ids WHERE owner_kind = ? AND owner_id = ?", o.kind, o.id); got != 0 {
			t.Errorf("external ids of deleted %s = %d, want 0", o.kind, got)
		}
		if got := count("SELECT COUNT(*) FROM images WHERE owner_kind = ? AND owner_id = ?", o.kind, o.id); got != 0 {
			t.Errorf("images of deleted %s = %d, want 0", o.kind, got)
		}
	}
	if got := count("SELECT COUNT(*) FROM watch_progress WHERE owner_kind = ? AND owner_id = ?", OwnerEpisode, doomed.episode.ID); got != 0 {
		t.Errorf("watch progress of deleted episode = %d, want 0", got)
	}

	// The other library and everything below it is untouched.
	if _, err := s.GetLibrary(ctx, kept.library.ID); err != nil {
		t.Fatalf("kept library vanished: %v", err)
	}
	if _, err := s.GetSeries(ctx, kept.series.ID); err != nil {
		t.Errorf("kept series vanished: %v", err)
	}
	if _, err := s.GetSeason(ctx, kept.season.ID); err != nil {
		t.Errorf("kept season vanished: %v", err)
	}
	if _, err := s.GetEpisode(ctx, kept.episode.ID); err != nil {
		t.Errorf("kept episode vanished: %v", err)
	}
	for _, o := range []struct{ kind, id string }{
		{OwnerSeries, kept.series.ID},
		{OwnerSeason, kept.season.ID},
		{OwnerEpisode, kept.episode.ID},
	} {
		if got := count("SELECT COUNT(*) FROM external_ids WHERE owner_kind = ? AND owner_id = ?", o.kind, o.id); got != 1 {
			t.Errorf("external ids of kept %s = %d, want 1", o.kind, got)
		}
		if got := count("SELECT COUNT(*) FROM images WHERE owner_kind = ? AND owner_id = ?", o.kind, o.id); got != 1 {
			t.Errorf("images of kept %s = %d, want 1", o.kind, got)
		}
	}
	if got := count("SELECT COUNT(*) FROM watch_progress WHERE owner_kind = ? AND owner_id = ?", OwnerEpisode, kept.episode.ID); got != 1 {
		t.Errorf("watch progress of kept episode = %d, want 1", got)
	}
}
