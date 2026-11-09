package catalog

import (
	"context"
	"errors"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/db/dbtest"
	"github.com/kownip/moss/internal/storage/local"
	"github.com/kownip/moss/internal/vodengine"
)

var _ local.Locator = (*Store)(nil)

func newTestStore(t *testing.T) *Store {
	t.Helper()
	database := dbtest.Open(t)
	return NewStore(database)
}

func mustLibrary(t *testing.T, s *Store) Library {
	t.Helper()
	l := Library{Name: "Films", Kind: KindMovies, RootPath: "/media/films"}
	if err := s.CreateLibrary(context.Background(), &l); err != nil {
		t.Fatal(err)
	}
	return l
}

func mustMovie(t *testing.T, s *Store, lib Library, title string, year int) Movie {
	t.Helper()
	m := Movie{LibraryID: lib.ID, Title: title, SortTitle: title, Year: year}
	if err := s.CreateMovie(context.Background(), &m); err != nil {
		t.Fatal(err)
	}
	return m
}

func mustFile(t *testing.T, s *Store, lib Library, m Movie, rel string, tracks []Track) VideoFile {
	t.Helper()
	f := VideoFile{
		OwnerKind: OwnerMovie, OwnerID: m.ID, LibraryID: lib.ID, RelPath: rel,
		Size: 100, MTime: time.UnixMilli(1000), Version: "v1",
	}
	if err := s.SaveVideoFile(context.Background(), &f, tracks); err != nil {
		t.Fatal(err)
	}
	return f
}

func TestLibraryRoundTrip(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)

	got, err := s.GetLibrary(ctx, lib.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.Name != "Films" || got.Kind != KindMovies || got.StorageType != "local" || got.RootPath != "/media/films" {
		t.Errorf("GetLibrary = %+v", got)
	}
	if !got.LastScanAt.IsZero() {
		t.Errorf("LastScanAt = %v, want zero", got.LastScanAt)
	}

	at := time.UnixMilli(5000)
	if err := s.TouchScan(ctx, lib.ID, at); err != nil {
		t.Fatal(err)
	}
	if got, _ = s.GetLibrary(ctx, lib.ID); !got.LastScanAt.Equal(at) {
		t.Errorf("LastScanAt = %v, want %v", got.LastScanAt, at)
	}

	if libs, err := s.ListLibraries(ctx); err != nil || len(libs) != 1 {
		t.Errorf("ListLibraries = %v, %v", libs, err)
	}
	if _, err := s.GetLibrary(ctx, "nope"); !errors.Is(err, ErrNotFound) {
		t.Errorf("unknown library err = %v, want ErrNotFound", err)
	}
	bad := Library{Name: "X", Kind: "music", RootPath: "/x"}
	if err := s.CreateLibrary(ctx, &bad); err == nil {
		t.Error("created a library with an invalid kind")
	}
}

func TestFindMovie(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)
	dune := mustMovie(t, s, lib, "Dune", 2021)
	mustMovie(t, s, lib, "Dune", 1984)
	untitled := mustMovie(t, s, lib, "Home Video", 0)

	tests := []struct {
		title string
		year  int
		want  string // movie id, "" for not found
	}{
		{"Dune", 2021, dune.ID},
		{"dune", 2021, dune.ID},
		{"Home Video", 0, untitled.ID},
		{"Dune", 0, ""},
		{"Dune", 1999, ""},
		{"Arrival", 2016, ""},
	}
	for _, tc := range tests {
		got, err := s.FindMovie(ctx, lib.ID, tc.title, tc.year)
		if tc.want == "" {
			if !errors.Is(err, ErrNotFound) {
				t.Errorf("FindMovie(%q, %d) = %+v, %v; want ErrNotFound", tc.title, tc.year, got, err)
			}
			continue
		}
		if err != nil || got.ID != tc.want {
			t.Errorf("FindMovie(%q, %d) = %+v, %v; want %s", tc.title, tc.year, got, err, tc.want)
		}
	}

	got, err := s.GetMovie(ctx, dune.ID)
	if err != nil || got.Title != "Dune" || got.Year != 2021 || got.MatchStatus != "unmatched" {
		t.Errorf("GetMovie = %+v, %v", got, err)
	}
}

func TestSaveVideoFile(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)
	m := mustMovie(t, s, lib, "Dune", 2021)

	f := mustFile(t, s, lib, m, "Dune (2021).mkv", []Track{
		{Type: "video", Number: 1, Codec: "h264", Width: 1920, Height: 1080, Default: true},
		{Type: "audio", Number: 1, Codec: "aac", Language: "eng", Channels: 2},
		{Type: "audio", Number: 2, Codec: "aac", Language: "fra", Channels: 6},
	})
	if f.ID == "" || f.AddedAt.IsZero() {
		t.Fatalf("insert did not fill ID/AddedAt: %+v", f)
	}

	tracks, err := s.ListTracks(ctx, f.ID)
	if err != nil || len(tracks) != 3 {
		t.Fatalf("ListTracks = %v, %v", tracks, err)
	}
	if tracks[0].Type != "audio" || tracks[0].Language != "eng" || tracks[2].Width != 1920 || !tracks[2].Default {
		t.Errorf("tracks = %+v", tracks)
	}

	// Update replaces the tracks and the version.
	f.Version = "v2"
	f.Edition = "4K"
	f.MediaInfo = []byte(`{"x":1}`)
	f.ProbedAt = time.UnixMilli(2000)
	if err := s.SaveVideoFile(ctx, &f, []Track{{Type: "audio", Number: 1, Codec: "opus"}}); err != nil {
		t.Fatal(err)
	}
	got, err := s.GetVideoFile(ctx, f.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.Version != "v2" || got.Edition != "4K" || string(got.MediaInfo) != `{"x":1}` || !got.ProbedAt.Equal(time.UnixMilli(2000)) {
		t.Errorf("GetVideoFile = %+v", got)
	}
	if tracks, _ := s.ListTracks(ctx, f.ID); len(tracks) != 1 || tracks[0].Codec != "opus" {
		t.Errorf("tracks after update = %+v", tracks)
	}

	ghost := VideoFile{ID: "nope", OwnerKind: OwnerMovie, OwnerID: m.ID, LibraryID: lib.ID, RelPath: "x.mkv"}
	if err := s.SaveVideoFile(ctx, &ghost, nil); !errors.Is(err, ErrNotFound) {
		t.Errorf("update of unknown file err = %v, want ErrNotFound", err)
	}
	dup := VideoFile{OwnerKind: OwnerMovie, OwnerID: m.ID, LibraryID: lib.ID, RelPath: "Dune (2021).mkv", Version: "v"}
	if err := s.SaveVideoFile(ctx, &dup, nil); err == nil {
		t.Error("saved a second file with the same path in a library")
	}
}

func TestRemovedFileLifecycle(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)
	m := mustMovie(t, s, lib, "Dune", 2021)
	f := mustFile(t, s, lib, m, "Dune (2021).mkv", nil)

	root, rel, err := s.Locate(ctx, f.ID)
	if err != nil || root != "/media/films" || rel != "Dune (2021).mkv" {
		t.Fatalf("Locate = %q, %q, %v", root, rel, err)
	}
	if _, _, err := s.Locate(ctx, "nope"); !errors.Is(err, vodengine.ErrNotFound) {
		t.Errorf("Locate unknown err = %v, want vodengine.ErrNotFound", err)
	}

	if err := s.MarkFileRemoved(ctx, f.ID, time.UnixMilli(3000)); err != nil {
		t.Fatal(err)
	}
	if _, _, err := s.Locate(ctx, f.ID); !errors.Is(err, vodengine.ErrNotFound) {
		t.Errorf("Locate removed err = %v, want vodengine.ErrNotFound", err)
	}
	files, err := s.ListVideoFiles(ctx, lib.ID)
	if err != nil || len(files) != 1 || !files[0].Removed() {
		t.Fatalf("ListVideoFiles = %+v, %v; want the removed file listed", files, err)
	}
	if _, err := s.GetMovie(ctx, m.ID); err != nil {
		t.Errorf("movie vanished when its only file was removed: %v", err)
	}

	// The file comes back: saving it with a zero RemovedAt restores it.
	files[0].RemovedAt = time.Time{}
	if err := s.SaveVideoFile(ctx, &files[0], nil); err != nil {
		t.Fatal(err)
	}
	if _, _, err := s.Locate(ctx, f.ID); err != nil {
		t.Errorf("Locate after return: %v", err)
	}
}

func TestPurgeRemoved(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)
	count := func(query string, args ...any) int {
		t.Helper()
		var n int
		if err := s.conn.QueryRowContext(ctx, s.q(query), args...).Scan(&n); err != nil {
			t.Fatal(err)
		}
		return n
	}

	gone := mustMovie(t, s, lib, "Gone", 2000)     // only file removed long ago
	shared := mustMovie(t, s, lib, "Shared", 2001) // one version removed, one live
	recent := mustMovie(t, s, lib, "Recent", 2002) // removed after the cutoff
	for _, id := range []string{gone.ID, shared.ID, recent.ID} {
		if _, err := s.conn.ExecContext(ctx, s.q(
			"INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES ('movie', ?, 'tmdb', ?)"), id, id); err != nil {
			t.Fatal(err)
		}
	}
	if err := s.ReplaceImages(ctx, OwnerMovie, gone.ID, ImagePoster, []Image{{FilePath: "p.jpg"}}); err != nil {
		t.Fatal(err)
	}
	if err := s.SaveProviderData(ctx, gone.ID, "tmdb", time.UnixMilli(1), []byte(`{}`)); err != nil {
		t.Fatal(err)
	}
	for _, id := range []string{gone.ID, shared.ID} {
		if _, err := s.conn.ExecContext(ctx, s.q(
			"INSERT INTO watch_progress (user_id, owner_kind, owner_id, position_ms, duration_ms, updated_at) VALUES ('u', 'movie', ?, 1, 2, 3)"), id); err != nil {
			t.Fatal(err)
		}
	}
	goneFile := mustFile(t, s, lib, gone, "gone.mkv", []Track{{Type: "audio", Number: 1}})
	sharedOld := mustFile(t, s, lib, shared, "shared-1080p.mkv", nil)
	mustFile(t, s, lib, shared, "shared-4k.mkv", nil)
	recentFile := mustFile(t, s, lib, recent, "recent.mkv", nil)

	old, newer := time.UnixMilli(1000), time.UnixMilli(9000)
	for id, at := range map[string]time.Time{goneFile.ID: old, sharedOld.ID: old, recentFile.ID: newer} {
		if err := s.MarkFileRemoved(ctx, id, at); err != nil {
			t.Fatal(err)
		}
	}

	n, err := s.PurgeRemoved(ctx, lib.ID, time.UnixMilli(5000))
	if err != nil || n != 2 {
		t.Fatalf("PurgeRemoved = %d, %v; want 2", n, err)
	}

	if _, err := s.GetMovie(ctx, gone.ID); !errors.Is(err, ErrNotFound) {
		t.Errorf("movie with no files left survived the purge: %v", err)
	}
	if got := count("SELECT COUNT(*) FROM external_ids WHERE owner_id = ?", gone.ID); got != 0 {
		t.Errorf("external ids of purged movie = %d, want 0", got)
	}
	if got := count("SELECT COUNT(*) FROM images WHERE owner_id = ?", gone.ID); got != 0 {
		t.Errorf("images of purged movie = %d, want 0", got)
	}
	if got := count("SELECT COUNT(*) FROM movie_provider_data WHERE movie_id = ?", gone.ID); got != 0 {
		t.Errorf("provider data of purged movie = %d, want 0", got)
	}
	if got := count("SELECT COUNT(*) FROM watch_progress WHERE owner_id = ?", gone.ID); got != 0 {
		t.Errorf("progress of purged movie = %d, want 0", got)
	}
	if got := count("SELECT COUNT(*) FROM watch_progress WHERE owner_id = ?", shared.ID); got != 1 {
		t.Errorf("progress of surviving movie = %d, want 1", got)
	}
	if got := count("SELECT COUNT(*) FROM tracks"); got != 0 {
		t.Errorf("tracks of purged file = %d, want 0", got)
	}
	for _, m := range []Movie{shared, recent} {
		if _, err := s.GetMovie(ctx, m.ID); err != nil {
			t.Errorf("movie %q was purged: %v", m.Title, err)
		}
	}
	if got := count("SELECT COUNT(*) FROM video_files WHERE owner_id = ?", shared.ID); got != 1 {
		t.Errorf("files of shared movie = %d, want 1", got)
	}
}

func TestUnprobedFilesListsLiveUnprobedFilesByPath(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)
	other := Library{Name: "Other", Kind: KindMovies, RootPath: "/media/other"}
	if err := s.CreateLibrary(ctx, &other); err != nil {
		t.Fatal(err)
	}
	m := mustMovie(t, s, lib, "Dune", 2021)
	om := mustMovie(t, s, other, "Heat", 1995)

	c := mustFile(t, s, lib, m, "c.mkv", nil)
	a := mustFile(t, s, lib, m, "a.mkv", nil)
	mustFile(t, s, lib, m, "b.mkv", nil)
	mustFile(t, s, other, om, "z.mkv", nil)
	probed := mustFile(t, s, lib, m, "probed.mkv", nil)
	probed.ProbedAt = time.UnixMilli(2000)
	if err := s.SaveVideoFile(ctx, &probed, nil); err != nil {
		t.Fatal(err)
	}
	if err := s.MarkFileRemoved(ctx, c.ID, time.UnixMilli(3000)); err != nil {
		t.Fatal(err)
	}

	got, total, err := s.UnprobedFiles(ctx, lib.ID, "", 0)
	if err != nil {
		t.Fatal(err)
	}
	var paths []string
	for _, f := range got {
		paths = append(paths, f.RelPath)
	}
	if total != 2 || len(paths) != 2 || paths[0] != "a.mkv" || paths[1] != "b.mkv" {
		t.Fatalf("unprobed = %v of %d, want a.mkv and b.mkv only (not probed, removed or other-library files)", paths, total)
	}
	if got[0].ID != a.ID || got[0].Size != 100 || got[0].Version != "v1" {
		t.Errorf("first file = %+v, want id, size and version filled", got[0])
	}

	page, total, err := s.UnprobedFiles(ctx, lib.ID, "a.mkv", 1)
	if err != nil || total != 2 || len(page) != 1 || page[0].RelPath != "b.mkv" {
		t.Errorf("page after a.mkv = %+v, %d, %v; want b.mkv with the total unchanged", page, total, err)
	}
	if page, _, _ = s.UnprobedFiles(ctx, lib.ID, "b.mkv", 10); len(page) != 0 {
		t.Errorf("page after the last = %+v, want empty", page)
	}
}
