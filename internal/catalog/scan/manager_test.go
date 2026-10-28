package scan

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/jobs"
)

// manager returns a Manager on a runner that is closed with the test.
func (f *fixture) manager() (*Manager, *jobs.Runner) {
	runner := jobs.NewRunner()
	f.t.Cleanup(runner.Close)
	return NewManager(f.scanner, runner), runner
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

func waitDone(t *testing.T, m *Manager, id string) Job {
	t.Helper()
	var job Job
	waitFor(t, "job "+id+" to finish", func() bool {
		var ok bool
		job, ok = m.Get(id)
		return ok && job.State != StateRunning
	})
	return job
}

func TestManagerRunsScanInBackground(t *testing.T) {
	f := newFixture(t)
	f.write("Dune (2021).mkv", "aa")
	f.write("Arrival (2016).mkv", "bb")
	m, _ := f.manager()

	started, err := m.Start(context.Background(), f.lib.ID)
	if err != nil {
		t.Fatal(err)
	}
	if started.State != StateRunning || started.LibraryID != f.lib.ID || started.ID == "" {
		t.Errorf("Start = %+v", started)
	}

	job := waitDone(t, m, started.ID)
	if job.State != StateCompleted || job.Error != "" {
		t.Fatalf("job = %+v", job)
	}
	if job.Result.Added != 2 || job.Result.Found != 2 {
		t.Errorf("Result = %+v", job.Result)
	}
	if job.FinishedAt.IsZero() || job.Progress.Phase != "cleaning" || job.Progress.Probed != 2 || job.Progress.ToProbe != 2 {
		t.Errorf("final job = %+v", job)
	}
	if latest, ok := m.Latest(f.lib.ID); !ok || latest.ID != started.ID {
		t.Errorf("Latest = %+v, %v", latest, ok)
	}

	// Once finished, the library can be scanned again.
	second, err := m.Start(context.Background(), f.lib.ID)
	if err != nil || second.ID == started.ID {
		t.Fatalf("second Start = %+v, %v", second, err)
	}
	if job := waitDone(t, m, second.ID); job.Result.Unchanged != 2 {
		t.Errorf("second Result = %+v", job.Result)
	}
}

func TestManagerAllowsOneScanPerLibrary(t *testing.T) {
	f := newFixture(t)
	f.write("Dune (2021).mkv", "aa")
	f.write("Arrival (2016).mkv", "bb")
	f.engine.gate = make(chan struct{})
	m, _ := f.manager()

	first, err := m.Start(context.Background(), f.lib.ID)
	if err != nil {
		t.Fatal(err)
	}
	waitFor(t, "probing to start", func() bool {
		job, _ := m.Get(first.ID)
		return job.Progress.Phase == "probing" && job.Progress.ToProbe == 2
	})

	dup, err := m.Start(context.Background(), f.lib.ID)
	if !errors.Is(err, ErrAlreadyRunning) || dup.ID != first.ID {
		t.Errorf("second Start = %+v, %v; want the running job and ErrAlreadyRunning", dup, err)
	}

	// A different library is not blocked.
	other := catalog.Library{Name: "Other", Kind: catalog.KindMovies, RootPath: t.TempDir()}
	if err := f.store.CreateLibrary(context.Background(), &other); err != nil {
		t.Fatal(err)
	}
	otherJob, err := m.Start(context.Background(), other.ID)
	if err != nil {
		t.Fatalf("Start on another library: %v", err)
	}
	if job := waitDone(t, m, otherJob.ID); job.State != StateCompleted {
		t.Errorf("other library job = %+v", job)
	}

	close(f.engine.gate)
	if job := waitDone(t, m, first.ID); job.State != StateCompleted || job.Result.Added != 2 {
		t.Errorf("first job = %+v", job)
	}
}

func TestManagerQueuedScanCountsAsDuplicate(t *testing.T) {
	f := newFixture(t)
	f.write("Dune (2021).mkv", "aa")
	f.engine.gate = make(chan struct{})
	m, runner := f.manager()
	runner.MaxRunningPerKind = 1

	first, err := m.Start(context.Background(), f.lib.ID)
	if err != nil {
		t.Fatal(err)
	}
	waitFor(t, "probing to start", func() bool {
		job, _ := m.Get(first.ID)
		return job.Progress.Phase == "probing"
	})

	other := catalog.Library{Name: "Other", Kind: catalog.KindMovies, RootPath: t.TempDir()}
	if err := f.store.CreateLibrary(context.Background(), &other); err != nil {
		t.Fatal(err)
	}
	queued, err := m.Start(context.Background(), other.ID)
	if err != nil {
		t.Fatal(err)
	}
	if queued.State != StateQueued || !queued.StartedAt.IsZero() || queued.CreatedAt.IsZero() {
		t.Fatalf("second library = %+v, want queued with zero started_at", queued)
	}

	dup, err := m.Start(context.Background(), other.ID)
	if !errors.Is(err, ErrAlreadyRunning) || dup.ID != queued.ID {
		t.Errorf("duplicate while queued = %+v, %v; want job %s and ErrAlreadyRunning", dup, err, queued.ID)
	}

	close(f.engine.gate)
	if job := waitDone(t, m, first.ID); job.State != StateCompleted {
		t.Errorf("first job = %+v", job)
	}
	waitFor(t, "queued scan to finish", func() bool {
		job, _ := m.Get(queued.ID)
		return job.State == StateCompleted
	})
}

func TestManagerCancel(t *testing.T) {
	f := newFixture(t)
	f.write("Dune (2021).mkv", "aa")
	f.engine.gate = make(chan struct{}) // never released
	m, _ := f.manager()

	job, err := m.Start(context.Background(), f.lib.ID)
	if err != nil {
		t.Fatal(err)
	}
	waitFor(t, "probing to start", func() bool {
		j, _ := m.Get(job.ID)
		return j.Progress.Phase == "probing"
	})

	if !m.Cancel(job.ID) {
		t.Fatal("Cancel reported the running job as not running")
	}
	if got := waitDone(t, m, job.ID); got.State != StateCanceled {
		t.Errorf("state = %q, want canceled", got.State)
	}
	if m.Cancel(job.ID) || m.Cancel("nope") {
		t.Error("Cancel of a finished or unknown job reported success")
	}
	if _, err := m.Start(context.Background(), f.lib.ID); err != nil {
		t.Errorf("Start after cancel: %v", err)
	}
}

func TestManagerOnlySeesScanJobs(t *testing.T) {
	f := newFixture(t)
	m, runner := f.manager()

	release := make(chan struct{})
	other, err := runner.Start("metadata", f.lib.ID, func(ctx context.Context, _ func(any)) (any, error) {
		<-release
		return nil, nil
	})
	if err != nil {
		t.Fatal(err)
	}
	defer close(release)

	if _, ok := m.Get(other.ID); ok {
		t.Error("Get returned a job that is not a scan")
	}
	if m.Cancel(other.ID) {
		t.Error("Cancel stopped a job that is not a scan")
	}
	if _, ok := m.Latest(f.lib.ID); ok {
		t.Error("Latest returned a job that is not a scan")
	}
	// A running metadata job for the same key does not block a scan.
	if _, err := m.Start(context.Background(), f.lib.ID); err != nil {
		t.Errorf("Start blocked by another kind of job: %v", err)
	}
}

func TestManagerReportsFailures(t *testing.T) {
	f := newFixture(t)
	m, runner := f.manager()
	runner.Logger = f.scanner.Logger

	if _, err := m.Start(context.Background(), "nope"); !errors.Is(err, catalog.ErrNotFound) {
		t.Errorf("unknown library err = %v, want ErrNotFound", err)
	}
	if _, ok := m.Latest("nope"); ok {
		t.Error("a job exists for an unknown library")
	}

	// An unusable root makes the job fail, with the reason recorded.
	gone := catalog.Library{Name: "Gone", Kind: catalog.KindMovies, RootPath: f.root + "/missing"}
	if err := f.store.CreateLibrary(context.Background(), &gone); err != nil {
		t.Fatal(err)
	}
	started, err := m.Start(context.Background(), gone.ID)
	if err != nil {
		t.Fatal(err)
	}
	job := waitDone(t, m, started.ID)
	if job.State != StateFailed || job.Error == "" {
		t.Errorf("job = %+v, want failed with a message", job)
	}
}

func TestManagerAllFilesFailedScanCompletes(t *testing.T) {
	f := newFixture(t)
	f.write("Dune (2021).mkv", "aa")
	f.write("Arrival (2016).mkv", "bb")
	f.engine.failPaths["Dune (2021).mkv"] = true
	f.engine.failPaths["Arrival (2016).mkv"] = true
	m, _ := f.manager()

	started, err := m.Start(context.Background(), f.lib.ID)
	if err != nil {
		t.Fatal(err)
	}
	job := waitDone(t, m, started.ID)
	if job.State != StateCompleted || job.Error != "" {
		t.Fatalf("job = %+v, want completed without an error", job)
	}
	if job.Result.FailedTotal != 2 || len(job.Result.Failed) != 2 {
		t.Errorf("Result = %+v, want both files reported as failed", job.Result)
	}
	if job.Result.Added != 2 {
		t.Errorf("Result.Added = %d, want 2", job.Result.Added)
	}
}

func TestManagerAfterRunnerClosed(t *testing.T) {
	f := newFixture(t)
	m, runner := f.manager()
	runner.Close()
	if _, err := m.Start(context.Background(), f.lib.ID); !errors.Is(err, jobs.ErrClosed) {
		t.Errorf("Start on a closed runner err = %v, want jobs.ErrClosed", err)
	}
}

// A finished scan leaves what it did in the job's log, so a client can poll
// the history instead of watching progress snapshots.
func TestManagerLogsScanEvents(t *testing.T) {
	f := newFixture(t)
	f.write("Dune (2021).mkv", "aa")
	f.write("Arrival (2016).mkv", "bb")
	m, runner := f.manager()

	started, err := m.Start(context.Background(), f.lib.ID)
	if err != nil {
		t.Fatal(err)
	}
	if job := waitDone(t, m, started.ID); job.State != StateCompleted {
		t.Fatalf("job = %+v", job)
	}
	page, ok := runner.Logs(started.ID, 0, 100)
	if !ok {
		t.Fatal("no log for the finished scan")
	}
	counts := map[string]int{}
	var lastSeq int64
	for _, e := range page.Items {
		if e.Seq <= lastSeq {
			t.Errorf("seq went backwards: %d after %d", e.Seq, lastSeq)
		}
		lastSeq = e.Seq
		counts[e.Message]++
	}
	if counts["scan: file added"] != 2 || counts["scan: finished"] != 1 {
		t.Errorf("log messages = %v", counts)
	}
	summary := page.Items[len(page.Items)-1]
	if summary.Message != "scan: finished" || summary.Level != "info" ||
		summary.Fields["added"] != int64(2) || summary.Fields["found"] != int64(2) {
		t.Errorf("summary = %+v", summary)
	}

	// Removing a file is logged on the next scan.
	if err := os.Remove(filepath.Join(f.root, "Arrival (2016).mkv")); err != nil {
		t.Fatal(err)
	}
	second, err := m.Start(context.Background(), f.lib.ID)
	if err != nil {
		t.Fatal(err)
	}
	if job := waitDone(t, m, second.ID); job.Result.Removed != 1 {
		t.Fatalf("second scan = %+v", job.Result)
	}
	page, _ = runner.Logs(second.ID, 0, 100)
	removed := 0
	for _, e := range page.Items {
		if e.Message == "scan: file removed" && e.Fields["path"] == "Arrival (2016).mkv" {
			removed++
		}
	}
	if removed != 1 {
		t.Errorf("log of the second scan has %d removed lines, want 1: %+v", removed, page.Items)
	}
}
