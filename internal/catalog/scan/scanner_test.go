package scan

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/db/dbtest"
	"github.com/kownip/moss/internal/platform/tasks"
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
	t        *testing.T
	database *sql.DB
	store    *catalog.Store
	engine   *fakeEngine
	scanner  *Scanner
	sched    *tasks.Scheduler
	starter  *Starter
	tclock   *fakeClock // the scheduler's clock: moves only in Advance
	lib      catalog.Library
	root     string
	clock    time.Time // the scanner's clock (removal and probe times)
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
	database := dbtest.Open(t)
	store := catalog.NewStore(database)
	root := t.TempDir()
	lib := catalog.Library{Name: name, Kind: kind, RootPath: root}
	if err := store.CreateLibrary(context.Background(), &lib); err != nil {
		t.Fatal(err)
	}
	engine := &fakeEngine{store: store, failPaths: map[string]bool{}}
	f := &fixture{t: t, store: store, engine: engine, lib: lib, root: root, clock: time.Now(),
		tclock: newFakeClock(time.Now())}
	f.scanner = New(store, engine)
	f.scanner.now = func() time.Time { return f.clock }
	f.database = database
	f.runScheduler()
	return f
}

// runScheduler builds a scheduler over the fixture's database, registers the
// scan kinds and runs it until the test ends. Calling it again, after closing
// the old one, is a restart.
func (f *fixture) runScheduler() {
	f.t.Helper()
	f.sched = tasks.New(tasks.Options{Store: tasks.NewStore(f.database), Clock: f.tclock, FlushInterval: 5 * time.Millisecond})
	Register(f.sched, f.scanner)
	f.starter = NewStarter(f.sched, f.store)
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	sched := f.sched
	go func() {
		defer close(done)
		if err := sched.Run(ctx); err != nil {
			f.t.Errorf("Run: %v", err)
		}
	}()
	f.t.Cleanup(func() {
		sched.Close()
		cancel()
		<-done
	})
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

// scan starts a scan of the fixture's library and waits for its job (the walk
// and every probe, retries included) to complete.
func (f *fixture) scan() Result {
	f.t.Helper()
	res, job := f.scanJob(f.lib.ID)
	if job.State != tasks.JobCompleted {
		f.t.Fatalf("scan job %s: %s", job.State, job.Error)
	}
	return res
}

// scanJob is scan for any library, returning the finished job whatever its state.
func (f *fixture) scanJob(libraryID string) (Result, tasks.Job) {
	f.t.Helper()
	job, _, err := f.starter.Start(context.Background(), libraryID, "")
	if err != nil {
		f.t.Fatalf("Start: %v", err)
	}
	job = f.finish(job.ID)
	res, err := JobResult(context.Background(), f.sched.Store(), job)
	if err != nil {
		f.t.Fatal(err)
	}
	return res, job
}

// backingOff reports whether the job has pending tasks and every one of them
// waits for a future run_after: nothing is running or due, so moving the clock
// cannot race a claim or fire a task timeout.
func (f *fixture) backingOff(jobID string) bool {
	ctx := context.Background()
	if running, _ := f.sched.Store().JobTasks(ctx, jobID, tasks.TaskRunning, 1); len(running) > 0 {
		return false
	}
	pending, _ := f.sched.Store().JobTasks(ctx, jobID, tasks.TaskPending, 0)
	for _, p := range pending {
		if !p.RunAfter.After(f.tclock.Now()) {
			return false
		}
	}
	return len(pending) > 0
}

// finish waits for the job to leave the active states. When nothing is running
// and the rest is waiting out a retry backoff, it moves the scheduler's clock
// past it.
func (f *fixture) finish(jobID string) tasks.Job {
	f.t.Helper()
	ctx := context.Background()
	deadline := time.Now().Add(10 * time.Second)
	for {
		job, err := f.sched.Store().GetJob(ctx, jobID)
		if err != nil {
			f.t.Fatal(err)
		}
		if !job.State.Active() {
			return job
		}
		if time.Now().After(deadline) {
			f.t.Fatalf("job %s still %s", jobID, job.State)
		}
		if f.backingOff(jobID) {
			f.tclock.Advance(10 * time.Minute)
		}
		time.Sleep(2 * time.Millisecond)
	}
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

func TestClassifyOutcome(t *testing.T) {
	tests := []struct {
		name      string
		succeeded int
		failed    int
		want      Outcome
	}{
		{name: "ok", succeeded: 3, failed: 0, want: OutcomeOK},
		{name: "zero files", succeeded: 0, failed: 0, want: OutcomeOK},
		{name: "partial", succeeded: 2, failed: 1, want: OutcomePartial},
		{name: "all failed", succeeded: 0, failed: 3, want: OutcomeAllFailed},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			if got := classifyOutcome(tc.succeeded, tc.failed); got != tc.want {
				t.Errorf("classifyOutcome(%d, %d) = %q, want %q", tc.succeeded, tc.failed, got, tc.want)
			}
		})
	}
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
	expect(t, "first", f.scan(), Result{Outcome: OutcomeOK, Found: 3, Added: 3})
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
	expect(t, "unchanged", f.scan(), Result{Outcome: OutcomeOK, Found: 3, Unchanged: 3})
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
	expect(t, "changed", f.scan(), Result{Outcome: OutcomeOK, Found: 3, Updated: 1, Unchanged: 2})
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
	expect(t, "removed", f.scan(), Result{Outcome: OutcomeOK, Found: 2, Unchanged: 2, Removed: 1})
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
	expect(t, "restored", f.scan(), Result{Outcome: OutcomeOK, Found: 3, Unchanged: 2, Restored: 1})
	if f.probes() != probesBefore || f.file("Arrival (2016).mp4").Removed() {
		t.Error("restored file was re-probed or is still flagged")
	}
	if tracks, _ := f.store.ListTracks(ctx, arrival.ID); len(tracks) != 3 {
		t.Errorf("tracks lost across remove/restore: %d", len(tracks))
	}
}

// A file whose probe fails for good is reported by its scan, is not asked again
// by later scans (the failed task blocks a new one), and is picked up by the
// automatic idle retry once the cause is fixed (Q20).
func TestScanProbeFailureIsNotRescannedButIdleRetried(t *testing.T) {
	f := newFixture(t)
	f.write("Broken (2000).mkv", "xx")
	f.write("Fine (2001).mkv", "yy")
	f.engine.failPaths["Broken (2000).mkv"] = true

	res := f.scan()
	expect(t, "first", res, Result{Outcome: OutcomePartial, Found: 2, Added: 2, Failed: []FileError{{}}, FailedTotal: 1})
	if res.Failed[0].RelPath != "Broken (2000).mkv" || res.Failed[0].Message == "" {
		t.Errorf("failed = %+v", res.Failed)
	}
	if !f.file("Broken (2000).mkv").ProbedAt.IsZero() || f.file("Fine (2001).mkv").ProbedAt.IsZero() {
		t.Error("probe state wrong after a partial failure")
	}
	probes := f.probes()

	// A rescan asks again, but the failed task of this version blocks the new
	// one: no probe runs, and the good file is untouched.
	expect(t, "rescan", f.scan(), Result{Outcome: OutcomeOK, Found: 2, Updated: 1, Unchanged: 1})
	if f.probes() != probes {
		t.Errorf("rescan probed again: %d -> %d", probes, f.probes())
	}

	// Fixed, and a day later the idle retry probes it without any scan.
	delete(f.engine.failPaths, "Broken (2000).mkv")
	f.tclock.Advance(25 * time.Hour)
	waitFor(t, "the idle retry to probe the file", func() bool {
		return !f.file("Broken (2000).mkv").ProbedAt.IsZero()
	})
	expect(t, "settled", f.scan(), Result{Outcome: OutcomeOK, Found: 2, Unchanged: 2})
}

func waitFor(t *testing.T, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for !cond() {
		if time.Now().After(deadline) {
			t.Fatalf("timed out waiting for %s", what)
		}
		time.Sleep(2 * time.Millisecond)
	}
}

func TestScanUnreadableDirectoryKeepsItsFiles(t *testing.T) {
	if os.Geteuid() == 0 {
		t.Skip("permissions do not apply to root")
	}
	f := newFixture(t)
	f.write("Locked/Vault (1999).mkv", "zz")
	f.write("Open (2000).mkv", "oo")
	expect(t, "first", f.scan(), Result{Outcome: OutcomeOK, Found: 2, Added: 2})

	locked := filepath.Join(f.root, "Locked")
	if err := os.Chmod(locked, 0o000); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.Chmod(locked, 0o755) })

	res := f.scan()
	expect(t, "locked", res, Result{Outcome: OutcomePartial, Found: 1, Unchanged: 1, Failed: []FileError{{}}, FailedTotal: 1})
	if f.file("Locked/Vault (1999).mkv").Removed() {
		t.Error("files in an unreadable directory were flagged as removed")
	}
}

func TestScanUnavailableRootRemovesNothing(t *testing.T) {
	f := newFixture(t)
	f.write("Dune (2021).mkv", "aa")
	f.scan()

	gone := f.root + ".unmounted"
	if err := os.Rename(f.root, gone); err != nil {
		t.Fatal(err)
	}
	if _, job := f.scanJob(f.lib.ID); job.State != tasks.JobFailed || job.Error == "" {
		t.Fatalf("scan of a missing root: job %s %q, want failed with a message", job.State, job.Error)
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
	expect(t, "removed", f.scan(), Result{Outcome: OutcomeOK, Found: 1, Unchanged: 1, Removed: 1})

	f.clock = f.clock.Add(23 * time.Hour)
	expect(t, "within grace", f.scan(), Result{Outcome: OutcomeOK, Found: 1, Unchanged: 1})
	if _, err := f.store.FindMovie(ctx, f.lib.ID, "Dune", 2021); err != nil {
		t.Errorf("movie purged inside the grace period: %v", err)
	}

	f.clock = f.clock.Add(2 * time.Hour)
	expect(t, "after grace", f.scan(), Result{Outcome: OutcomeOK, Found: 1, Unchanged: 1, Purged: 1})
	if _, err := f.store.FindMovie(ctx, f.lib.ID, "Dune", 2021); !errors.Is(err, catalog.ErrNotFound) {
		t.Errorf("movie survived the purge: %v", err)
	}
	if _, err := f.store.FindMovie(ctx, f.lib.ID, "Arrival", 2016); err != nil {
		t.Errorf("unrelated movie lost: %v", err)
	}
}

// A panic in the engine fails that file's task (after its attempts), not the
// process, and the other file is probed.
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

func TestScanReportsWalkProgress(t *testing.T) {
	f := newFixture(t)
	f.write("Dune (2021).mkv", "aa")
	f.write("Sub/Arrival (2016).mkv", "bb")
	_, job := f.scanJob(f.lib.ID)

	var p Progress
	if err := json.Unmarshal(job.Progress, &p); err != nil {
		t.Fatalf("job progress %q: %v", job.Progress, err)
	}
	if p.Phase != "walked" || p.Found != 2 {
		t.Errorf("final progress = %+v, want walked with 2 found", p)
	}
	if job.TasksFailed != 0 || job.TasksDone != 3 { // the walk and two probes
		t.Errorf("task counters: done %d failed %d, want 3 and 0", job.TasksDone, job.TasksFailed)
	}
}

func TestScanFailedListIsCapped(t *testing.T) {
	const files = maxFailed + 5
	f := newFixture(t)
	for i := 0; i < files; i++ {
		rel := fmt.Sprintf("Broken (%04d).mkv", i)
		f.write(rel, "xx")
		f.engine.failPaths[rel] = true
	}

	res := f.scan()
	if len(res.Failed) != maxFailed {
		t.Errorf("len(Failed) = %d, want %d", len(res.Failed), maxFailed)
	}
	if res.FailedTotal != files {
		t.Errorf("FailedTotal = %d, want %d", res.FailedTotal, files)
	}
	if res.Outcome != OutcomeAllFailed {
		t.Errorf("Outcome = %q, want %q", res.Outcome, OutcomeAllFailed)
	}
	b, err := json.Marshal(res)
	if err != nil {
		t.Fatal(err)
	}
	if want := fmt.Sprintf(`"failed_total":%d`, files); !strings.Contains(string(b), want) {
		t.Errorf("result JSON = %s, want %s", b, want)
	}
}

func TestScanAcceptsShowsLibraries(t *testing.T) {
	ctx := context.Background()
	f := newShowFixture(t)
	f.write("Show (2020)/Season 1/Show - S01E01.mkv", "aa")
	expect(t, "shows", f.scan(), Result{Outcome: OutcomeOK, Found: 1, Added: 1})
	if _, _, err := f.starter.Start(ctx, "nope", ""); !errors.Is(err, catalog.ErrNotFound) {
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
	if !strings.Contains(string(b), `"failed_total":0`) {
		t.Errorf("empty Result = %s, want failed_total 0", b)
	}
	b, _ = json.Marshal(Result{Found: 1, Failed: []FileError{{RelPath: "a.mkv", Message: "bad"}}})
	if !strings.Contains(string(b), `"failed":[{"path":"a.mkv","message":"bad"}]`) {
		t.Errorf("Result with a failure = %s", b)
	}
}
