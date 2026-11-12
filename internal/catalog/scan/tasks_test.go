package scan

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"sync"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/tasks"
)

// probeTaskOf is the task the walk would enqueue for the file at rel, as the
// scheduler would hand it to the handler.
func (f *fixture) probeTaskOf(rel string) tasks.Task {
	f.t.Helper()
	nt := probeTask(f.file(rel))
	return tasks.Task{Kind: nt.Kind, Key: nt.Key, Payload: nt.Payload}
}

// The probe handler checks that its work is still needed when it runs (the
// task may have waited in the queue for a long time) and does nothing when it
// is not.
func TestProbeRechecksBeforeRunning(t *testing.T) {
	ctx := context.Background()
	f := newFixture(t)
	f.write("Broken (2000).mkv", "xx")
	f.engine.failPaths["Broken (2000).mkv"] = true // the scan leaves it unprobed
	f.write("Fine (2001).mkv", "yy")
	f.scan()
	delete(f.engine.failPaths, "Broken (2000).mkv")

	run := func(name string, task tasks.Task, wantProbes int) {
		t.Helper()
		before := f.probes()
		if err := f.scanner.probe(ctx, task, nil); err != nil {
			t.Fatalf("%s: %v", name, err)
		}
		if got := f.probes() - before; got != wantProbes {
			t.Errorf("%s: engine probed %d times, want %d", name, got, wantProbes)
		}
	}

	run("already probed at this version", f.probeTaskOf("Fine (2001).mkv"), 0)

	gone := f.probeTaskOf("Fine (2001).mkv")
	var p probePayload
	_ = json.Unmarshal(gone.Payload, &p)
	p.FileID = "no-such-file"
	gone.Payload, _ = json.Marshal(p)
	run("file row gone", gone, 0)

	stale := f.probeTaskOf("Broken (2000).mkv")
	p = probePayload{FileID: f.file("Broken (2000).mkv").ID, Version: "an-older-version", Path: "x"}
	stale.Payload, _ = json.Marshal(p)
	run("version superseded", stale, 0)
	if !f.file("Broken (2000).mkv").ProbedAt.IsZero() {
		t.Error("a superseded task probed the file")
	}

	if err := f.store.MarkFileRemoved(ctx, f.file("Broken (2000).mkv").ID, time.Now()); err != nil {
		t.Fatal(err)
	}
	run("file removed", f.probeTaskOf("Broken (2000).mkv"), 0)
	if err := f.store.MarkFileRestored(ctx, f.file("Broken (2000).mkv").ID); err != nil {
		t.Fatal(err)
	}

	run("still needed", f.probeTaskOf("Broken (2000).mkv"), 1)
	if got := f.file("Broken (2000).mkv"); got.ProbedAt.IsZero() || got.Container != "matroska" {
		t.Errorf("file after the probe = %+v", got)
	}
	if tracks, _ := f.store.ListTracks(ctx, f.file("Broken (2000).mkv").ID); len(tracks) != 3 {
		t.Errorf("tracks = %d, want 3", len(tracks))
	}
}

// ProbeNow probes a file the scan left unprobed and saves the result; a file
// that already has one is returned without asking the engine; a failure
// leaves the row unprobed so the next play tries again.
func TestProbeNow(t *testing.T) {
	ctx := context.Background()
	f := newFixture(t)
	f.write("Broken (2000).mkv", "xx")
	f.engine.failPaths["Broken (2000).mkv"] = true
	f.write("Fine (2001).mkv", "yy")
	f.scan()
	broken, fine := f.file("Broken (2000).mkv"), f.file("Fine (2001).mkv")

	before := f.probes()
	if _, err := f.scanner.ProbeNow(ctx, broken.ID); err == nil {
		t.Fatal("ProbeNow of a file the engine refuses returned no error")
	}
	if !f.file("Broken (2000).mkv").ProbedAt.IsZero() {
		t.Error("a failed probe stamped the file")
	}

	delete(f.engine.failPaths, "Broken (2000).mkv")
	got, err := f.scanner.ProbeNow(ctx, broken.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.ProbedAt.IsZero() || len(got.MediaInfo) == 0 || got.Container != "matroska" {
		t.Errorf("returned file = %+v", got)
	}
	if saved := f.file("Broken (2000).mkv"); saved.ProbedAt.IsZero() {
		t.Error("ProbeNow did not save the result")
	}
	if tracks, _ := f.store.ListTracks(ctx, broken.ID); len(tracks) != 3 {
		t.Errorf("tracks = %d, want 3", len(tracks))
	}
	afterBroken := f.probes()
	if afterBroken-before != 2 {
		t.Errorf("engine probed %d times for the broken file, want 2", afterBroken-before)
	}

	if _, err := f.scanner.ProbeNow(ctx, fine.ID); err != nil {
		t.Fatal(err)
	}
	if f.probes() != afterBroken {
		t.Error("ProbeNow probed a file that already had a result")
	}
}

// A probe error the parser says is final is permanent: one attempt, no backoff.
func TestProbeUnsupportedFormatIsPermanent(t *testing.T) {
	f := newFixture(t)
	f.write("Broken (2000).mkv", "xx")
	f.engine.failPaths["Broken (2000).mkv"] = true
	f.scan()
	// Permanent means the first attempt was the only one.
	failed, err := f.sched.Store().JobTasks(context.Background(), f.lastJobID(), tasks.TaskFailed, 0)
	if err != nil || len(failed) != 1 || failed[0].Attempts != 1 || failed[0].RetryAt.IsZero() {
		t.Fatalf("failed tasks = %+v, %v; want one failed after 1 attempt with an idle retry due", failed, err)
	}
	if f.probes() != 1 {
		t.Errorf("probes = %d, want 1", f.probes())
	}
}

func (f *fixture) lastJobID() string {
	f.t.Helper()
	jobs, err := f.sched.Store().ListJobs(context.Background())
	if err != nil || len(jobs) == 0 {
		f.t.Fatalf("jobs = %v, %v", jobs, err)
	}
	return jobs[len(jobs)-1].ID
}

// An error that is not final (a panic, an I/O error) gets three attempts with
// the kind's backoff before the task fails.
func TestProbeRetriesWithBackoff(t *testing.T) {
	f := newFixture(t)
	f.write("Evil (2000).mkv", "xx")
	f.engine.panicPaths = map[string]bool{"Evil (2000).mkv": true}

	job, _, err := f.starter.Start(context.Background(), f.lib.ID, "")
	if err != nil {
		t.Fatal(err)
	}
	waitFor(t, "the first attempt", func() bool { return f.probes() == 1 })
	waitFor(t, "the backoff", func() bool { return f.backingOff(job.ID) })
	f.tclock.Advance(59 * time.Second)
	time.Sleep(20 * time.Millisecond)
	if f.probes() != 1 {
		t.Fatalf("retried before the one-minute backoff: %d probes", f.probes())
	}
	f.tclock.Advance(2 * time.Second)
	waitFor(t, "the second attempt", func() bool { return f.probes() == 2 })
	waitFor(t, "the second backoff", func() bool { return f.backingOff(job.ID) })
	f.tclock.Advance(9 * time.Minute)
	time.Sleep(20 * time.Millisecond)
	if f.probes() != 2 {
		t.Fatalf("retried before the ten-minute backoff: %d probes", f.probes())
	}
	f.tclock.Advance(2 * time.Minute)
	job = f.finish(job.ID)
	if f.probes() != 3 || job.TasksFailed != 1 || job.State != tasks.JobCompleted {
		t.Errorf("probes %d, job %s with %d failed tasks; want 3 attempts and one failed task", f.probes(), job.State, job.TasksFailed)
	}
}

// A file that changes between its probe task being queued and the probe
// finishing is probed again at its new version, and the old result is dropped.
func TestVersionSupersessionDuringProbe(t *testing.T) {
	ctx := context.Background()
	f := newFixture(t)
	f.write("Dune (2021).mkv", "aa")
	f.engine.gate = make(chan struct{})

	job, _, err := f.starter.Start(ctx, f.lib.ID, "")
	if err != nil {
		t.Fatal(err)
	}
	waitFor(t, "the first probe to start", func() bool { return f.probes() == 1 })
	v1 := f.file("Dune (2021).mkv")

	f.write("Dune (2021).mkv", "a much longer replacement")
	again, promoted, err := f.starter.Start(ctx, f.lib.ID, "")
	if err != nil || !promoted || again.ID != job.ID {
		t.Fatalf("second Start = %+v, promoted %v, %v; want the same job promoted", again, promoted, err)
	}
	waitFor(t, "the walk to see the new version", func() bool {
		return f.file("Dune (2021).mkv").Version != v1.Version
	})
	close(f.engine.gate)
	f.finish(job.ID)

	got := f.file("Dune (2021).mkv")
	if got.ID != v1.ID || got.Version == v1.Version || got.ProbedAt.IsZero() {
		t.Errorf("file = %+v, want the same id at a new version, probed", got)
	}
	if f.probes() != 2 {
		t.Errorf("probes = %d, want 2 (old version discarded, new probed)", f.probes())
	}
	if !reflect.DeepEqual(f.invalidatedSince(0), []string{v1.ID}) {
		t.Errorf("invalidated %v, want [%s]", f.invalidatedSince(0), v1.ID)
	}
}

// walkTree is a library whose walk order is "", A, B, C, D.
func (f *fixture) walkTree() {
	f.write("A/Alpha (2001).mkv", "1")
	f.write("B/Bravo (2002).mkv", "2")
	f.write("B/Bravo (2002) - 4K.mkv", "22")
	f.write("C/Charlie (2003).mkv", "3")
	f.write("D/Delta (2004).mkv", "4")
}

// holdWalkAt makes the walk block, once, after finishing directory dir, until
// its context ends. visited collects every directory the walk finishes.
func (f *fixture) holdWalkAt(dir string) (reached <-chan struct{}, visited func() []string) {
	var (
		mu    sync.Mutex
		seen  []string
		first = true
		ch    = make(chan struct{})
	)
	f.scanner.afterDir = func(ctx context.Context, rel string) {
		mu.Lock()
		seen = append(seen, rel)
		hold := rel == dir && first
		if hold {
			first = false
		}
		mu.Unlock()
		if hold {
			close(ch)
			<-ctx.Done()
		}
	}
	return ch, func() []string {
		mu.Lock()
		defer mu.Unlock()
		return append([]string(nil), seen...)
	}
}

func (f *fixture) checkpointOf(jobID string) walkState {
	f.t.Helper()
	pending, err := f.sched.Store().JobTasks(context.Background(), jobID, tasks.TaskPending, 0)
	if err != nil {
		f.t.Fatal(err)
	}
	for _, task := range pending {
		if task.Kind == KindWalk {
			var st walkState
			if err := json.Unmarshal(task.Checkpoint, &st); err != nil {
				f.t.Fatalf("checkpoint %q: %v", task.Checkpoint, err)
			}
			return st
		}
	}
	f.t.Fatal("no pending walk task")
	return walkState{}
}

// Pausing a scan mid-walk saves a checkpoint; resuming continues after the last
// finished directory with the same scan id and counters, and the files of the
// finished directories are not indexed again.
func TestWalkResumesFromCheckpoint(t *testing.T) {
	ctx := context.Background()
	f := newFixture(t)
	f.walkTree()
	reached, visited := f.holdWalkAt("B")

	job, _, err := f.starter.Start(ctx, f.lib.ID, "")
	if err != nil {
		t.Fatal(err)
	}
	<-reached
	if err := f.sched.PauseJob(ctx, job.ID); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "the walk to be requeued", func() bool {
		p, _ := f.sched.Store().JobTasks(ctx, job.ID, tasks.TaskPending, 0)
		for _, task := range p {
			if task.Kind == KindWalk {
				return true
			}
		}
		return false
	})
	cp := f.checkpointOf(job.ID)
	if cp.Last == nil || *cp.Last != "B" || cp.ScanID == "" || cp.Result.Found != 3 || cp.Result.Added != 3 {
		t.Fatalf("checkpoint = %+v (last %v), want B finished with 3 files added", cp, cp.Last)
	}
	if !reflect.DeepEqual(visited(), []string{"", "A", "B"}) {
		t.Fatalf("visited before the pause = %v", visited())
	}
	if _, err := f.store.GetLibrary(ctx, f.lib.ID); err != nil {
		t.Fatal(err)
	}

	if err := f.sched.ResumeJob(ctx, job.ID); err != nil {
		t.Fatal(err)
	}
	done := f.finish(job.ID)
	if done.State != tasks.JobCompleted {
		t.Fatalf("job %s: %s", done.State, done.Error)
	}
	if got := visited(); !reflect.DeepEqual(got, []string{"", "A", "B", "C", "D"}) {
		t.Errorf("directories finished = %v, want each once, in order, none redone after the resume", got)
	}
	res, err := JobResult(ctx, f.sched.Store(), done)
	if err != nil {
		t.Fatal(err)
	}
	expect(t, "resumed", res, Result{Outcome: OutcomeOK, Found: 5, Added: 5})
	for _, rel := range []string{"A/Alpha (2001).mkv", "D/Delta (2004).mkv"} {
		if got := f.file(rel); got.Removed() || got.ProbedAt.IsZero() {
			t.Errorf("%s = %+v, want live and probed", rel, got)
		}
	}
	if f.probes() != 5 {
		t.Errorf("probes = %d, want 5, one per file", f.probes())
	}
}

// The removed-files pass uses the scan id kept across the resume: a file the
// walk saw before the interruption is not flagged, one that vanished from the
// part still to walk is.
func TestRemovedFilesPassAfterResume(t *testing.T) {
	ctx := context.Background()
	f := newFixture(t)
	f.walkTree()
	expect(t, "first", f.scan(), Result{Outcome: OutcomeOK, Found: 5, Added: 5})
	f.engine.mu.Lock()
	f.engine.invalidated = nil
	f.engine.mu.Unlock()

	reached, _ := f.holdWalkAt("B")
	job, _, err := f.starter.Start(ctx, f.lib.ID, "")
	if err != nil {
		t.Fatal(err)
	}
	<-reached
	if err := f.sched.PauseJob(ctx, job.ID); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "the walk to stop", func() bool {
		p, _ := f.sched.Store().JobTasks(ctx, job.ID, tasks.TaskPending, 0)
		return len(p) == 1
	})

	// While paused: one file vanishes from the part not yet walked, one from the
	// part already walked.
	gone, walked := "D/Delta (2004).mkv", "A/Alpha (2001).mkv"
	for _, rel := range []string{gone, walked} {
		if err := os.Remove(filepath.Join(f.root, filepath.FromSlash(rel))); err != nil {
			t.Fatal(err)
		}
	}
	if err := f.sched.ResumeJob(ctx, job.ID); err != nil {
		t.Fatal(err)
	}
	done := f.finish(job.ID)
	res, err := JobResult(ctx, f.sched.Store(), done)
	if err != nil {
		t.Fatal(err)
	}
	// Found counts the three files seen before the pause and C after it; D is
	// gone, and A, stamped before the pause, is left for the next scan to flag.
	expect(t, "resumed", res, Result{Outcome: OutcomeOK, Found: 4, Unchanged: 4, Removed: 1})
	if !f.file(gone).Removed() {
		t.Errorf("%s was not flagged removed", gone)
	}
	if f.file(walked).Removed() {
		t.Errorf("%s was flagged removed although the interrupted scan had seen it: the scan id was not kept", walked)
	}
	if got := f.invalidatedSince(0); len(got) != 1 || got[0] != f.file(gone).ID {
		t.Errorf("invalidated %v, want only %s", got, f.file(gone).ID)
	}

	// The next scan, with a new id, catches the other one.
	expect(t, "next scan", f.scan(), Result{Outcome: OutcomeOK, Found: 3, Unchanged: 3, Removed: 1})
	if !f.file(walked).Removed() {
		t.Errorf("%s still live after a full scan", walked)
	}
}

// A restart (the scheduler closed and a new one run on the same database)
// resumes the walk from its checkpoint like a pause does.
func TestWalkResumesAfterRestart(t *testing.T) {
	ctx := context.Background()
	f := newFixture(t)
	f.walkTree()
	reached, visited := f.holdWalkAt("C")

	job, _, err := f.starter.Start(ctx, f.lib.ID, "")
	if err != nil {
		t.Fatal(err)
	}
	<-reached
	go f.sched.Close() // interrupts the held walk, which unblocks on its context
	waitFor(t, "the walk to be requeued", func() bool {
		p, _ := f.sched.Store().JobTasks(ctx, job.ID, tasks.TaskPending, 0)
		for _, task := range p {
			if task.Kind == KindWalk && len(task.Checkpoint) > 0 {
				return true
			}
		}
		return false
	})

	f.runScheduler()
	done := f.finish(job.ID)
	if done.State != tasks.JobCompleted {
		t.Fatalf("job %s: %s", done.State, done.Error)
	}
	if got := visited(); !reflect.DeepEqual(got, []string{"", "A", "B", "C", "D"}) {
		t.Errorf("directories finished = %v, want each once across the restart", got)
	}
	res, _ := JobResult(ctx, f.sched.Store(), done)
	expect(t, "restarted", res, Result{Outcome: OutcomeOK, Found: 5, Added: 5})
}

// Directories compare in the order the walk visits them.
func TestDirCompare(t *testing.T) {
	order := []string{"", "A", "A/a", "A/b", "B", "B/x/y", "C"}
	for i, a := range order {
		for j, b := range order {
			want := 0
			if i < j {
				want = -1
			} else if i > j {
				want = 1
			}
			if got := dirCompare(a, b); got != want {
				t.Errorf("dirCompare(%q, %q) = %d, want %d", a, b, got, want)
			}
		}
	}
	if !isAncestorDir("", "A") || !isAncestorDir("A", "A/b") || isAncestorDir("A", "A") || isAncestorDir("A", "AB") || isAncestorDir("", "") {
		t.Error("isAncestorDir wrong")
	}
}

// Starting a scan whose job is active promotes it to requested and returns it
// (Q12); a timed start never promotes and never lowers.
func TestStartScanPromotesActiveJob(t *testing.T) {
	ctx := context.Background()
	f := newFixture(t)
	f.write("Dune (2021).mkv", "aa")
	reached, _ := f.holdWalkAt("")

	started, err := f.starter.StartTimed(ctx, f.lib.ID)
	if err != nil || !started {
		t.Fatalf("StartTimed = %v, %v", started, err)
	}
	<-reached
	first, err := f.sched.Store().ListJobs(ctx, tasks.JobQueued, tasks.JobRunning)
	if err != nil || len(first) != 1 || first[0].Priority != tasks.PriorityNormal || first[0].CreatedBy != "" {
		t.Fatalf("jobs = %+v, %v; want one normal job made by the system", first, err)
	}

	if started, err := f.starter.StartTimed(ctx, f.lib.ID); err != nil || started {
		t.Errorf("StartTimed on an active scan = %v, %v; want not started", started, err)
	}
	job, promoted, err := f.starter.Start(ctx, f.lib.ID, "user-1")
	if err != nil || !promoted || job.ID != first[0].ID || job.Priority != tasks.PriorityRequested {
		t.Fatalf("Start = %+v, promoted %v, %v; want job %s promoted to requested", job, promoted, err, first[0].ID)
	}
	again, promoted, err := f.starter.Start(ctx, f.lib.ID, "user-2")
	if err != nil || !promoted || again.ID != job.ID || again.Priority != tasks.PriorityRequested {
		t.Errorf("repeated Start = %+v, promoted %v, %v", again, promoted, err)
	}
	if started, err := f.starter.StartTimed(ctx, f.lib.ID); err != nil || started {
		t.Errorf("StartTimed after promotion = %v, %v", started, err)
	}
	if got, _ := f.sched.Store().GetJob(ctx, job.ID); got.Priority != tasks.PriorityRequested {
		t.Errorf("job priority = %s, a timed start lowered it", got.Priority)
	}
	if jobs, _ := f.sched.Store().ListJobs(ctx, tasks.JobQueued, tasks.JobRunning); len(jobs) != 1 {
		t.Errorf("%d active scan jobs, want 1", len(jobs))
	}
	// Releasing the hold lets the scan finish; the library can be scanned again.
	f.sched.CancelJob(ctx, job.ID)
	f.finish(job.ID)
	if fresh, promoted, err := f.starter.Start(ctx, f.lib.ID, ""); err != nil || promoted || fresh.ID == job.ID {
		t.Errorf("Start after the job ended = %+v, promoted %v, %v; want a new job", fresh, promoted, err)
	}
}

// A scan of another library does not collide with the first.
func TestScansOfDifferentLibrariesAreIndependent(t *testing.T) {
	ctx := context.Background()
	f := newFixture(t)
	f.write("Dune (2021).mkv", "aa")
	other := catalog.Library{Name: "Other", Kind: catalog.KindMovies, RootPath: t.TempDir()}
	if err := f.store.CreateLibrary(ctx, &other); err != nil {
		t.Fatal(err)
	}
	a, _, err := f.starter.Start(ctx, f.lib.ID, "")
	if err != nil {
		t.Fatal(err)
	}
	b, promoted, err := f.starter.Start(ctx, other.ID, "")
	if err != nil || promoted || a.ID == b.ID {
		t.Fatalf("second library: %+v, promoted %v, %v", b, promoted, err)
	}
	f.finish(a.ID)
	f.finish(b.ID)
}

// Cancelling a scan stops its probes and frees the library for a new scan.
func TestCancelScanJob(t *testing.T) {
	ctx := context.Background()
	f := newFixture(t)
	f.write("Dune (2021).mkv", "aa")
	f.engine.gate = make(chan struct{}) // never released
	job, _, err := f.starter.Start(ctx, f.lib.ID, "")
	if err != nil {
		t.Fatal(err)
	}
	waitFor(t, "the probe to start", func() bool { return f.probes() == 1 })
	if err := f.sched.CancelJob(ctx, job.ID); err != nil {
		t.Fatal(err)
	}
	if got := f.finish(job.ID); got.State != tasks.JobCanceled {
		t.Errorf("state = %s, want canceled", got.State)
	}
	if _, promoted, err := f.starter.Start(ctx, f.lib.ID, ""); err != nil || promoted {
		t.Errorf("Start after cancel: promoted %v, %v", promoted, err)
	}
}

// Files are looked up and stamped in batches: a directory bigger than one batch
// is indexed whole, and every file ends up stamped by the one scan id.
func TestWalkBatchesLargeDirectories(t *testing.T) {
	ctx := context.Background()
	f := newFixture(t)
	old := enqueueBatch
	enqueueBatch = 7
	t.Cleanup(func() { enqueueBatch = old })
	const n = 7*2 + 3
	for i := 0; i < n; i++ {
		f.write("Big/Film "+itoa(i)+" (2000).mkv", "x")
	}
	expect(t, "first", f.scan(), Result{Outcome: OutcomeOK, Found: n, Added: n})
	expect(t, "second", f.scan(), Result{Outcome: OutcomeOK, Found: n, Unchanged: n})
	left, err := f.store.UnstampedFiles(ctx, f.lib.ID, "no-such-scan")
	if err != nil || len(left) != n {
		t.Fatalf("UnstampedFiles = %d, %v; want all %d", len(left), err, n)
	}
}

func itoa(i int) string {
	b, _ := json.Marshal(i)
	return string(b)
}

// JobResult merges the walk's counters with the failed probe tasks.
func TestJobResultReadsFailedTasks(t *testing.T) {
	f := newFixture(t)
	f.write("A (2001).mkv", "1")
	f.write("B (2002).mkv", "2")
	f.engine.failPaths["B (2002).mkv"] = true
	res, job := f.scanJob(f.lib.ID)
	if job.TasksFailed != 1 {
		t.Fatalf("TasksFailed = %d", job.TasksFailed)
	}
	expect(t, "result", res, Result{Outcome: OutcomePartial, Found: 2, Added: 2, Failed: []FileError{{}}, FailedTotal: 1})
	if res.Failed[0].RelPath != "B (2002).mkv" {
		t.Errorf("failed = %+v", res.Failed)
	}
}

func TestFailedProbesListsFailuresByFile(t *testing.T) {
	f := newFixture(t)
	f.write("A (2001).mkv", "1")
	f.write("B (2002).mkv", "2")
	f.engine.failPaths["B (2002).mkv"] = true
	f.scan()

	got, err := FailedProbes(context.Background(), f.sched.Store())
	if err != nil {
		t.Fatal(err)
	}
	if len(got) != 1 {
		t.Fatalf("failed probes = %+v, want one", got)
	}
	files, err := f.store.ListVideoFiles(context.Background(), f.lib.ID)
	if err != nil {
		t.Fatal(err)
	}
	var bad catalog.VideoFile
	for _, vf := range files {
		if vf.RelPath == "B (2002).mkv" {
			bad = vf
		}
	}
	fp, ok := got[bad.ID]
	if !ok || fp.Version != bad.Version || fp.Error == "" || fp.Attempts != 1 || fp.TaskID == "" || fp.At.IsZero() {
		t.Errorf("failure of %s = %+v, %v; want its version, error, one attempt, task id and time", bad.ID, fp, ok)
	}
}
