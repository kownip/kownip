package scan

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/vodengine"
)

func (f *fixture) episodeFiles() []catalog.VideoFile {
	f.t.Helper()
	files, err := f.store.ListVideoFiles(context.Background(), f.lib.ID)
	if err != nil {
		f.t.Fatal(err)
	}
	return files
}

func TestScanShowLifecycle(t *testing.T) {
	ctx := context.Background()
	f := newShowFixture(t)
	const (
		wireE1 = "The Wire (2002)/Season 1/The Wire - S01E01 - The Target.mkv"
		wireE2 = "The Wire (2002)/Season 1/The Wire - S01E02 - The Detail.mkv"
		wireS2 = "The Wire (2002)/Season 2/The Wire - S02E01 - Ebb Tide.mkv"
		other  = "Other Show/Season 1/other.show.1x01.mkv"
	)
	f.write(wireE1, "aaaa")
	f.write(wireE2, "bbbbbbbb")
	f.write(wireS2, "cc")
	f.write(other, "dd")
	f.write("notes.txt", "not a video")
	f.write(".hidden/Secret - S01E01.mkv", "hidden")

	// First scan: one series with two seasons plus another series.
	expect(t, "first", f.scan(), Result{Outcome: OutcomeOK, Found: 4, Added: 4})
	if got := f.probes(); got != 4 {
		t.Errorf("probes = %d, want 4", got)
	}
	wire, err := f.store.FindSeries(ctx, f.lib.ID, "The Wire", 2002)
	if err != nil {
		t.Fatal(err)
	}
	if wire.SortTitle != "wire" || wire.MatchStatus != catalog.MatchUnmatched {
		t.Errorf("series = %+v", wire)
	}
	if _, err := f.store.FindSeries(ctx, f.lib.ID, "Other Show", 0); err != nil {
		t.Fatal(err)
	}
	seasons, err := f.store.ListSeasons(ctx, wire.ID)
	if err != nil || len(seasons) != 2 || seasons[0].Number != 1 || seasons[1].Number != 2 {
		t.Fatalf("seasons = %+v, %v", seasons, err)
	}
	episodes, err := f.store.ListEpisodes(ctx, seasons[0].ID)
	if err != nil || len(episodes) != 2 || episodes[0].Number != 1 || episodes[1].Number != 2 {
		t.Fatalf("episodes = %+v, %v", episodes, err)
	}
	if episodes[0].SeriesID != wire.ID || episodes[0].SeasonID != seasons[0].ID {
		t.Errorf("episode links = %+v", episodes[0])
	}

	e1 := f.file(wireE1)
	if e1.OwnerKind != catalog.OwnerEpisode || e1.OwnerID != episodes[0].ID {
		t.Errorf("file owner = %s %s, want episode %s", e1.OwnerKind, e1.OwnerID, episodes[0].ID)
	}
	if e1.Edition != "" {
		t.Errorf("edition = %q, want empty", e1.Edition)
	}
	if e1.ProbedAt.IsZero() || e1.Container != "matroska" || e1.DurationMS != 7_200_000 || len(e1.MediaInfo) == 0 {
		t.Errorf("probe result not stored: %+v", e1)
	}
	if files, err := f.store.ListEpisodeFiles(ctx, episodes[0].ID); err != nil || len(files) != 1 || files[0].ID != e1.ID {
		t.Errorf("episode files = %+v, %v", files, err)
	}
	if tracks, err := f.store.ListTracks(ctx, e1.ID); err != nil || len(tracks) != 3 {
		t.Fatalf("tracks = %+v, %v", tracks, err)
	}
	if got, _ := f.store.GetLibrary(ctx, f.lib.ID); got.LastScanAt.IsZero() {
		t.Error("LastScanAt not recorded")
	}

	// Nothing changed: no probes, no new records, no invalidations.
	invalidatedBefore := f.invalidations()
	expect(t, "unchanged", f.scan(), Result{Outcome: OutcomeOK, Found: 4, Unchanged: 4})
	if got := f.invalidatedSince(invalidatedBefore); len(got) != 0 {
		t.Errorf("unchanged scan invalidated %v", got)
	}
	if got := f.probes(); got != 4 {
		t.Errorf("probes after unchanged scan = %d, want 4", got)
	}
	if got, _ := f.store.ListSeries(ctx, f.lib.ID); len(got) != 2 {
		t.Errorf("unchanged scan created series: %+v", got)
	}

	// A file is replaced by different content: invalidate, re-probe, same ids.
	invalidatedBefore = f.invalidations()
	oldVersion := f.file(wireE2).Version
	before := f.file(wireE2)
	f.write(wireE2, "a longer replacement")
	expect(t, "changed", f.scan(), Result{Outcome: OutcomeOK, Found: 4, Updated: 1, Unchanged: 3})
	after := f.file(wireE2)
	if after.ID != before.ID || after.OwnerID != before.OwnerID || after.Version == oldVersion || after.ProbedAt.IsZero() {
		t.Errorf("changed file = %+v (before %+v)", after, before)
	}
	if got := f.invalidatedSince(invalidatedBefore); f.probes() != 5 || len(got) != 1 || got[0] != before.ID {
		t.Errorf("probes = %d, invalidated %v, want only %s", f.probes(), got, before.ID)
	}

	// A file disappears: flagged, not deleted; the series and episodes stay.
	s2 := f.file(wireS2)
	away := filepath.Join(f.root, filepath.FromSlash(wireS2))
	moved := away + ".away"
	if err := os.Rename(away, moved); err != nil {
		t.Fatal(err)
	}
	invalidatedBefore = f.invalidations()
	expect(t, "removed", f.scan(), Result{Outcome: OutcomeOK, Found: 3, Unchanged: 3, Removed: 1})
	if !f.file(wireS2).Removed() {
		t.Error("missing file not flagged as removed")
	}
	if got := f.invalidatedSince(invalidatedBefore); len(got) != 1 || got[0] != s2.ID {
		t.Errorf("removed file: invalidated %v, want only %s", got, s2.ID)
	}
	if _, _, err := f.store.Locate(ctx, s2.ID); !errors.Is(err, vodengine.ErrNotFound) {
		t.Errorf("Locate of removed file err = %v", err)
	}
	if _, err := f.store.GetSeries(ctx, wire.ID); err != nil {
		t.Errorf("series lost when its file was removed: %v", err)
	}
	if _, err := f.store.GetEpisode(ctx, s2.OwnerID); err != nil {
		t.Errorf("episode lost when its file was removed: %v", err)
	}

	// The same file comes back untouched: restored without a probe.
	if err := os.Rename(moved, away); err != nil {
		t.Fatal(err)
	}
	probesBefore := f.probes()
	expect(t, "restored", f.scan(), Result{Outcome: OutcomeOK, Found: 4, Unchanged: 3, Restored: 1})
	if f.probes() != probesBefore || f.file(wireS2).Removed() {
		t.Error("restored file was re-probed or is still flagged")
	}
	if tracks, _ := f.store.ListTracks(ctx, s2.ID); len(tracks) != 3 {
		t.Errorf("tracks lost across remove/restore: %d", len(tracks))
	}
}

func TestScanShowMultiEpisodeAndSkippedFiles(t *testing.T) {
	ctx := context.Background()
	f := newShowFixture(t)
	const (
		first   = "Show (2020)/Season 1/Show - S01E01E02 - Pilot.mkv"
		second  = "Show (2020)/Season 1/Show - S01E03-E04 - Two Parter.mkv"
		extras  = "Show (2020)/Season 1/behind the scenes.mkv"
		noTitle = "S01E01.mkv"
	)
	f.write(first, "aa")
	f.write(second, "bb")
	f.write(extras, "cc")
	f.write(noTitle, "dd")

	// The two multi-episode files are indexed; the extra without an episode
	// marker and the episode without a discernible series title are skipped.
	expect(t, "first", f.scan(), Result{Outcome: OutcomeOK, Found: 4, Added: 2})
	if got := f.probes(); got != 2 {
		t.Errorf("probes = %d, want 2", got)
	}
	files := f.episodeFiles()
	if len(files) != 2 {
		t.Fatalf("video files = %+v, want 2", files)
	}
	for _, vf := range files {
		if vf.RelPath == extras || vf.RelPath == noTitle {
			t.Errorf("skipped file was indexed: %+v", vf)
		}
	}

	show, err := f.store.FindSeries(ctx, f.lib.ID, "Show", 2020)
	if err != nil {
		t.Fatal(err)
	}
	seasons, err := f.store.ListSeasons(ctx, show.ID)
	if err != nil || len(seasons) != 1 {
		t.Fatalf("seasons = %+v, %v", seasons, err)
	}
	episodes, err := f.store.ListEpisodes(ctx, seasons[0].ID)
	if err != nil || len(episodes) != 4 {
		t.Fatalf("episodes = %+v, %v", episodes, err)
	}

	// One video file row per multi-episode file, owned by its first episode.
	if got := f.file(first); got.OwnerID != episodes[0].ID {
		t.Errorf("%s owner = %s, want %s", first, got.OwnerID, episodes[0].ID)
	}
	if got := f.file(second); got.OwnerID != episodes[2].ID {
		t.Errorf("%s owner = %s, want %s", second, got.OwnerID, episodes[2].ID)
	}
	if files, err := f.store.ListEpisodeFiles(ctx, episodes[0].ID); err != nil || len(files) != 1 {
		t.Errorf("episode 1 files = %+v, %v", files, err)
	}
	if files, err := f.store.ListEpisodeFiles(ctx, episodes[1].ID); err != nil || len(files) != 0 {
		t.Errorf("episode 2 files = %+v, %v; want none (the file belongs to episode 1)", files, err)
	}

	// Skipped files are still on disk and are still seen, but nothing is
	// created for them on later scans either.
	expect(t, "settled", f.scan(), Result{Outcome: OutcomeOK, Found: 4, Unchanged: 2})
	if got, _ := f.store.ListSeries(ctx, f.lib.ID); len(got) != 1 {
		t.Errorf("series = %+v, want only Show", got)
	}
}

func TestScanShowPurgesAfterGracePeriod(t *testing.T) {
	f := newShowFixture(t)
	f.scanner.PurgeGrace = 24 * time.Hour
	const rel = "Show (2020)/Season 1/Show - S01E01.mkv"
	f.write(rel, "aa")
	f.scan()
	file := f.file(rel)
	series, err := f.store.FindSeries(context.Background(), f.lib.ID, "Show", 2020)
	if err != nil {
		t.Fatal(err)
	}

	if err := os.Remove(filepath.Join(f.root, filepath.FromSlash(rel))); err != nil {
		t.Fatal(err)
	}
	expect(t, "removed", f.scan(), Result{Outcome: OutcomeOK, Found: 0, Removed: 1})

	f.clock = f.clock.Add(23 * time.Hour)
	expect(t, "within grace", f.scan(), Result{Outcome: OutcomeOK})
	if _, err := f.store.GetVideoFile(context.Background(), file.ID); err != nil {
		t.Errorf("file purged inside the grace period: %v", err)
	}

	f.clock = f.clock.Add(2 * time.Hour)
	expect(t, "after grace", f.scan(), Result{Outcome: OutcomeOK, Purged: 1})
	if _, err := f.store.GetVideoFile(context.Background(), file.ID); !errors.Is(err, catalog.ErrNotFound) {
		t.Errorf("file survived the purge: %v", err)
	}
	// The emptied owner chain goes with the file: no episode, no season,
	// no series.
	if _, err := f.store.GetEpisode(context.Background(), file.OwnerID); !errors.Is(err, catalog.ErrNotFound) {
		t.Errorf("episode row survived the purge: %v", err)
	}
	seasons, err := f.store.ListSeasons(context.Background(), series.ID)
	if err != nil || len(seasons) != 0 {
		t.Errorf("seasons after purge = %+v, %v; want none", seasons, err)
	}
	if _, err := f.store.GetSeries(context.Background(), series.ID); !errors.Is(err, catalog.ErrNotFound) {
		t.Errorf("series row survived the purge: %v", err)
	}
}
