package scan

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/db"
	"github.com/kownip/moss/internal/vodengine"
)

// fakeEngine stands in for vod. Like the real engine it can only probe an id
// that the Source (here: Store.Locate) resolves.
type fakeEngine struct {
	vodengine.Engine // unused methods panic on the nil interface

	store *catalog.Store

	mu          sync.Mutex
	probes      int
	invalidated []string
	failPaths   map[string]bool // rel paths whose probe fails
	panicPaths  map[string]bool // rel paths whose probe panics
	gate        chan struct{}   // when set, Probe blocks until it is closed or ctx ends
}

func (e *fakeEngine) Probe(ctx context.Context, id string) (*vodengine.MediaInfo, error) {
	if _, _, err := e.store.Locate(ctx, id); err != nil {
		return nil, err
	}
	f, err := e.store.GetVideoFile(ctx, id)
	if err != nil {
		return nil, err
	}
	e.mu.Lock()
	e.probes++
	fail, boom := e.failPaths[f.RelPath], e.panicPaths[f.RelPath]
	e.mu.Unlock()
	if boom {
		panic("parser bug")
	}
	if fail {
		return nil, vodengine.ErrUnsupportedFormat
	}
	if e.gate != nil {
		select {
		case <-e.gate:
		case <-ctx.Done():
			return nil, ctx.Err()
		}
	}
	return &vodengine.MediaInfo{
		ID: id, Container: "matroska", DurationMS: 7_200_000,
		Tracks: []vodengine.Track{
			{Type: vodengine.TrackVideo, Number: 1, CodecName: "h264", Default: true,
				Video: &vodengine.VideoInfo{Width: 1920, Height: 1080}},
			{Type: vodengine.TrackAudio, Number: 1, CodecName: "aac", Language: "eng", Default: true,
				Audio: &vodengine.AudioInfo{Channels: 6}},
			{Type: vodengine.TrackAudio, Number: 2, CodecName: "aac", Language: "fra",
				Audio: &vodengine.AudioInfo{Channels: 2}},
		},
	}, nil
}

func (e *fakeEngine) Invalidate(id string) {
	e.mu.Lock()
	e.invalidated = append(e.invalidated, id)
	e.mu.Unlock()
}

type fixture struct {
	t       *testing.T
	store   *catalog.Store
	engine  *fakeEngine
	scanner *Scanner
	lib     catalog.Library
	root    string
	clock   time.Time
}

func newFixture(t *testing.T) *fixture {
	t.Helper()
	return newKindFixture(t, catalog.KindMovies, "Films")
}

func newShowFixture(t *testing.T) *fixture {
	t.Helper()
	return newKindFixture(t, catalog.KindShows, "Shows")
}

func newKindFixture(t *testing.T, kind, name string) *fixture {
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
	root := t.TempDir()
	lib := catalog.Library{Name: name, Kind: kind, RootPath: root}
	if err := store.CreateLibrary(context.Background(), &lib); err != nil {
		t.Fatal(err)
	}
	engine := &fakeEngine{store: store, failPaths: map[string]bool{}}
	f := &fixture{t: t, store: store, engine: engine, lib: lib, root: root, clock: time.Now()}
	f.scanner = New(store, engine)
	f.scanner.now = func() time.Time { return f.clock }
	return f
}

func (f *fixture) write(rel, content string) {
	f.t.Helper()
	path := filepath.Join(f.root, filepath.FromSlash(rel))
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		f.t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
		f.t.Fatal(err)
	}
}

func (f *fixture) scan() Result {
	f.t.Helper()
	res, err := f.scanner.Scan(context.Background(), f.lib.ID)
	if err != nil {
		f.t.Fatalf("Scan: %v", err)
	}
	return res
}

func (f *fixture) file(rel string) catalog.VideoFile {
	f.t.Helper()
	files, err := f.store.ListVideoFiles(context.Background(), f.lib.ID)
	if err != nil {
		f.t.Fatal(err)
	}
	for _, vf := range files {
		if vf.RelPath == rel {
			return vf
		}
	}
	f.t.Fatalf("no video file %q in the catalog", rel)
	return catalog.VideoFile{}
}

func (f *fixture) probes() int {
	f.engine.mu.Lock()
	defer f.engine.mu.Unlock()
	return f.engine.probes
}

func (f *fixture) invalidations() int {
	f.engine.mu.Lock()
	defer f.engine.mu.Unlock()
	return len(f.engine.invalidated)
}

// invalidatedSince returns the ids passed to Invalidate after the first n.
func (f *fixture) invalidatedSince(n int) []string {
	f.engine.mu.Lock()
	defer f.engine.mu.Unlock()
	return append([]string(nil), f.engine.invalidated[n:]...)
}

func expect(t *testing.T, name string, got, want Result) {
	t.Helper()
	if len(got.Failed) != len(want.Failed) {
		t.Errorf("%s: Failed = %+v, want %d entries", name, got.Failed, len(want.Failed))
	}
	got.Failed, want.Failed = nil, nil
	if !reflect.DeepEqual(got, want) {
		t.Errorf("%s: result = %+v, want %+v", name, got, want)
	}
}

func TestScanLifecycle(t *testing.T) {
	ctx := context.Background()
	f := newFixture(t)
	f.write("Dune (2021)/Dune (2021).mkv", "aaaa")
	f.write("Dune (2021)/Dune (2021) - 4K.mkv", "bbbbbbbb")
	f.write("Arrival (2016).mp4", "cc")
	f.write("notes.txt", "not a video")
	f.write(".hidden/Secret (2000).mkv", "hidden")

	// First scan: three videos, two movies (the Dune files are versions of one).
	expect(t, "first", f.scan(), Result{Found: 3, Added: 3})
	if got := f.probes(); got != 3 {
		t.Errorf("probes = %d, want 3", got)
	}
	dune, err := f.store.FindMovie(ctx, f.lib.ID, "Dune", 2021)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := f.store.FindMovie(ctx, f.lib.ID, "Arrival", 2016); err != nil {
		t.Fatal(err)
	}
	plain, fourK := f.file("Dune (2021)/Dune (2021).mkv"), f.file("Dune (2021)/Dune (2021) - 4K.mkv")
	if plain.OwnerID != dune.ID || fourK.OwnerID != dune.ID {
		t.Errorf("Dune files belong to %q and %q, want both %q", plain.OwnerID, fourK.OwnerID, dune.ID)
	}
	if fourK.Edition != "4K" || plain.Edition != "" {
		t.Errorf("editions = %q and %q", plain.Edition, fourK.Edition)
	}
	if plain.ProbedAt.IsZero() || plain.Container != "matroska" || plain.DurationMS != 7_200_000 || len(plain.MediaInfo) == 0 {
		t.Errorf("probe result not stored: %+v", plain)
	}
	tracks, err := f.store.ListTracks(ctx, plain.ID)
	if err != nil || len(tracks) != 3 {
		t.Fatalf("tracks = %+v, %v", tracks, err)
	}
	if tracks[2].Width != 1920 || tracks[0].Channels != 6 || tracks[0].Language != "eng" {
		t.Errorf("track details = %+v", tracks)
	}
	if got, _ := f.store.GetLibrary(ctx, f.lib.ID); got.LastScanAt.IsZero() {
		t.Error("LastScanAt not recorded")
	}

	// Nothing changed: no probes, no invalidations.
	invalidatedBefore := f.invalidations()
	expect(t, "unchanged", f.scan(), Result{Found: 3, Unchanged: 3})
	if got := f.invalidatedSince(invalidatedBefore); len(got) != 0 {
		t.Errorf("unchanged scan invalidated %v", got)
	}
	if got := f.probes(); got != 3 {
		t.Errorf("probes after unchanged scan = %d, want 3", got)
	}

	// A file is replaced by different content: invalidate, re-probe, same id.
	invalidatedBefore = f.invalidations()
	f.write("Arrival (2016).mp4", "a longer replacement")
	oldVersion := f.file("Arrival (2016).mp4").Version
	arrival := f.file("Arrival (2016).mp4")
	expect(t, "changed", f.scan(), Result{Found: 3, Updated: 1, Unchanged: 2})
	after := f.file("Arrival (2016).mp4")
	if after.ID != arrival.ID || after.Version == oldVersion || after.ProbedAt.IsZero() {
		t.Errorf("changed file = %+v (before %+v)", after, arrival)
	}
	if got := f.invalidatedSince(invalidatedBefore); f.probes() != 4 || len(got) != 1 || got[0] != arrival.ID {
		t.Errorf("probes = %d, invalidated %v, want only %s", f.probes(), got, arrival.ID)
	}

	// A file disappears: flagged, not deleted; its movie stays.
	away := filepath.Join(f.root, "Arrival (2016).mp4")
	moved := away + ".away"
	if err := os.Rename(away, moved); err != nil {
		t.Fatal(err)
	}
	invalidatedBefore = f.invalidations()
	expect(t, "removed", f.scan(), Result{Found: 2, Unchanged: 2, Removed: 1})
	if !f.file("Arrival (2016).mp4").Removed() {
		t.Error("missing file not flagged as removed")
	}
	if got := f.invalidatedSince(invalidatedBefore); len(got) != 1 || got[0] != arrival.ID {
		t.Errorf("removed file: invalidated %v, want only %s", got, arrival.ID)
	}
	if _, _, err := f.store.Locate(ctx, arrival.ID); !errors.Is(err, vodengine.ErrNotFound) {
		t.Errorf("Locate of removed file err = %v", err)
	}
	if _, err := f.store.FindMovie(ctx, f.lib.ID, "Arrival", 2016); err != nil {
		t.Errorf("movie lost when its file was removed: %v", err)
	}

	// The same file comes back untouched: restored without a probe.
	if err := os.Rename(moved, away); err != nil {
		t.Fatal(err)
	}
	probesBefore := f.probes()
	expect(t, "restored", f.scan(), Result{Found: 3, Unchanged: 2, Restored: 1})
	if f.probes() != probesBefore || f.file("Arrival (2016).mp4").Removed() {
		t.Error("restored file was re-probed or is still flagged")
	}
	if tracks, _ := f.store.ListTracks(ctx, arrival.ID); len(tracks) != 3 {
		t.Errorf("tracks lost across remove/restore: %d", len(tracks))
	}
}

func TestScanProbeFailureIsRetried(t *testing.T) {
	f := newFixture(t)
	f.write("Broken (2000).mkv", "xx")
	f.write("Fine (2001).mkv", "yy")
	f.engine.failPaths["Broken (2000).mkv"] = true

	res := f.scan()
	expect(t, "first", res, Result{Found: 2, Added: 2, Failed: []FileError{{}}})
	if res.Failed[0].RelPath != "Broken (2000).mkv" {
		t.Errorf("failed path = %q", res.Failed[0].RelPath)
	}
	if !f.file("Broken (2000).mkv").ProbedAt.IsZero() || f.file("Fine (2001).mkv").ProbedAt.IsZero() {
		t.Error("probe state wrong after a partial failure")
	}

	// Still broken: retried, still reported, the good file untouched.
	probes := f.probes()
	res = f.scan()
	expect(t, "retry", res, Result{Found: 2, Updated: 1, Unchanged: 1, Failed: []FileError{{}}})
	if f.probes() != probes+1 {
		t.Errorf("probes = %d, want %d", f.probes(), probes+1)
	}

	// Fixed: the next scan succeeds and stops retrying.
	delete(f.engine.failPaths, "Broken (2000).mkv")
	expect(t, "fixed", f.scan(), Result{Found: 2, Updated: 1, Unchanged: 1})
	if f.file("Broken (2000).mkv").ProbedAt.IsZero() {
		t.Error("file still unprobed after a successful retry")
	}
	expect(t, "settled", f.scan(), Result{Found: 2, Unchanged: 2})
}

func TestScanUnreadableDirectoryKeepsItsFiles(t *testing.T) {
	if os.Geteuid() == 0 {
		t.Skip("permissions do not apply to root")
	}
	f := newFixture(t)
	f.write("Locked/Vault (1999).mkv", "zz")
	f.write("Open (2000).mkv", "oo")
	expect(t, "first", f.scan(), Result{Found: 2, Added: 2})

	locked := filepath.Join(f.root, "Locked")
	if err := os.Chmod(locked, 0o000); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.Chmod(locked, 0o755) })

	res := f.scan()
	expect(t, "locked", res, Result{Found: 1, Unchanged: 1, Failed: []FileError{{}}})
	if f.file("Locked/Vault (1999).mkv").Removed() {
		t.Error("files in an unreadable directory were flagged as removed")
	}
}

func TestScanUnavailableRootRemovesNothing(t *testing.T) {
	ctx := context.Background()
	f := newFixture(t)
	f.write("Dune (2021).mkv", "aa")
	f.scan()

	gone := f.root + ".unmounted"
	if err := os.Rename(f.root, gone); err != nil {
		t.Fatal(err)
	}
	if _, err := f.scanner.Scan(ctx, f.lib.ID); err == nil {
		t.Fatal("Scan succeeded on a missing root")
	}
	if f.file("Dune (2021).mkv").Removed() {
		t.Error("an unavailable root flagged files as removed")
	}
}

func TestScanPurgesAfterGracePeriod(t *testing.T) {
	ctx := context.Background()
	f := newFixture(t)
	f.scanner.PurgeGrace = 24 * time.Hour
	f.write("Dune (2021).mkv", "aa")
	f.write("Arrival (2016).mkv", "bb")
	f.scan()

	if err := os.Remove(filepath.Join(f.root, "Dune (2021).mkv")); err != nil {
		t.Fatal(err)
	}
	expect(t, "removed", f.scan(), Result{Found: 1, Unchanged: 1, Removed: 1})

	f.clock = f.clock.Add(23 * time.Hour)
	expect(t, "within grace", f.scan(), Result{Found: 1, Unchanged: 1})
	if _, err := f.store.FindMovie(ctx, f.lib.ID, "Dune", 2021); err != nil {
		t.Errorf("movie purged inside the grace period: %v", err)
	}

	f.clock = f.clock.Add(2 * time.Hour)
	expect(t, "after grace", f.scan(), Result{Found: 1, Unchanged: 1, Purged: 1})
	if _, err := f.store.FindMovie(ctx, f.lib.ID, "Dune", 2021); !errors.Is(err, catalog.ErrNotFound) {
		t.Errorf("movie survived the purge: %v", err)
	}
	if _, err := f.store.FindMovie(ctx, f.lib.ID, "Arrival", 2016); err != nil {
		t.Errorf("unrelated movie lost: %v", err)
	}
}

func TestScanSurvivesProbePanic(t *testing.T) {
	f := newFixture(t)
	f.write("Evil (2000).mkv", "xx")
	f.write("Fine (2001).mkv", "yy")
	f.engine.panicPaths = map[string]bool{"Evil (2000).mkv": true}

	res := f.scan()
	if res.Added != 2 || len(res.Failed) != 1 || res.Failed[0].RelPath != "Evil (2000).mkv" {
		t.Fatalf("Result = %+v", res)
	}
	if !f.file("Evil (2000).mkv").ProbedAt.IsZero() || f.file("Fine (2001).mkv").ProbedAt.IsZero() {
		t.Error("probe state wrong after a panic")
	}
}

func TestScanReportsProgress(t *testing.T) {
	f := newFixture(t)
	f.write("Dune (2021).mkv", "aa")
	f.write("Arrival (2016).mkv", "bb")

	var mu sync.Mutex
	var seen []Progress
	_, err := f.scanner.ScanWithProgress(context.Background(), f.lib.ID, func(p Progress) {
		mu.Lock()
		seen = append(seen, p)
		mu.Unlock()
	})
	if err != nil {
		t.Fatal(err)
	}
	phases := []string{}
	for _, p := range seen {
		if len(phases) == 0 || phases[len(phases)-1] != p.Phase {
			phases = append(phases, p.Phase)
		}
	}
	if want := []string{"walking", "indexing", "probing", "cleaning"}; !reflect.DeepEqual(phases, want) {
		t.Errorf("phases = %v, want %v", phases, want)
	}
	last := seen[len(seen)-1]
	if last.Found != 2 || last.ToProbe != 2 || last.Probed != 2 {
		t.Errorf("final progress = %+v", last)
	}
}

func TestScanAcceptsShowsLibraries(t *testing.T) {
	ctx := context.Background()
	f := newShowFixture(t)
	f.write("Show (2020)/Season 1/Show - S01E01.mkv", "aa")
	expect(t, "shows", f.scan(), Result{Found: 1, Added: 1})
	if _, err := f.scanner.Scan(ctx, "nope"); !errors.Is(err, catalog.ErrNotFound) {
		t.Errorf("unknown library err = %v, want ErrNotFound", err)
	}
}

func TestResultJSONListsAreNeverNull(t *testing.T) {
	b, err := json.Marshal(Result{})
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(b), `"failed":[]`) {
		t.Errorf("empty Result = %s, want failed as []", b)
	}
	b, _ = json.Marshal(Result{Found: 1, Failed: []FileError{{RelPath: "a.mkv", Message: "bad"}}})
	if !strings.Contains(string(b), `"failed":[{"path":"a.mkv","message":"bad"}]`) {
		t.Errorf("Result with a failure = %s", b)
	}
}
