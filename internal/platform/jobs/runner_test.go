package jobs

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"strings"
	"sync"
	"testing"
	"time"
)

func discardLogger() *slog.Logger {
	return slog.New(slog.NewTextHandler(io.Discard, nil))
}

func newRunner(t *testing.T) *Runner {
	t.Helper()
	r := NewRunner()
	t.Cleanup(r.Close)
	return r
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

func waitDone(t *testing.T, r *Runner, id string) Job {
	t.Helper()
	var job Job
	waitFor(t, "job "+id+" to finish", func() bool {
		var ok bool
		job, ok = r.Get(id)
		return ok && job.State != StateRunning
	})
	return job
}

// blocked returns a Func that reports once, then waits for release or ctx.
func blocked(release <-chan struct{}) Func {
	return func(ctx context.Context, report func(any)) (any, error) {
		report("started")
		select {
		case <-release:
			return "released", nil
		case <-ctx.Done():
			return nil, ctx.Err()
		}
	}
}

func TestRunnerRunsJob(t *testing.T) {
	r := newRunner(t)
	started, err := r.Start("scan", "lib1", func(ctx context.Context, report func(any)) (any, error) {
		report(1)
		report(2)
		return "done", nil
	})
	if err != nil {
		t.Fatal(err)
	}
	if started.State != StateRunning || started.Kind != "scan" || started.Key != "lib1" || started.ID == "" {
		t.Errorf("Start = %+v", started)
	}

	job := waitDone(t, r, started.ID)
	if job.State != StateCompleted || job.Result != "done" || job.Progress != 2 || job.Error != "" || job.FinishedAt.IsZero() {
		t.Errorf("job = %+v", job)
	}
	if latest, ok := r.Latest("scan", "lib1"); !ok || latest.ID != started.ID {
		t.Errorf("Latest = %+v, %v", latest, ok)
	}
	if _, ok := r.Latest("scan", "other"); ok {
		t.Error("Latest found a job for an unused key")
	}
}

func TestRunnerOneJobPerKindAndKey(t *testing.T) {
	r := newRunner(t)
	release := make(chan struct{})
	first, err := r.Start("scan", "lib1", blocked(release))
	if err != nil {
		t.Fatal(err)
	}

	dup, err := r.Start("scan", "lib1", blocked(release))
	if !errors.Is(err, ErrAlreadyRunning) || dup.ID != first.ID {
		t.Errorf("duplicate Start = %+v, %v; want the running job and ErrAlreadyRunning", dup, err)
	}
	otherKey, err := r.Start("scan", "lib2", blocked(release))
	if err != nil {
		t.Errorf("same kind, other key: %v", err)
	}
	otherKind, err := r.Start("metadata", "lib1", blocked(release))
	if err != nil {
		t.Errorf("same key, other kind: %v", err)
	}

	close(release)
	for _, id := range []string{first.ID, otherKey.ID, otherKind.ID} {
		if job := waitDone(t, r, id); job.State != StateCompleted {
			t.Errorf("job %s = %+v", id, job)
		}
	}
	if _, err := r.Start("scan", "lib1", blocked(release)); err != nil {
		t.Errorf("Start after the first finished: %v", err)
	}
}

func TestRunnerCancel(t *testing.T) {
	r := newRunner(t)
	job, err := r.Start("scan", "lib1", blocked(make(chan struct{})))
	if err != nil {
		t.Fatal(err)
	}
	waitFor(t, "job to start", func() bool { j, _ := r.Get(job.ID); return j.Progress == "started" })

	if !r.Cancel(job.ID) {
		t.Fatal("Cancel of a running job returned false")
	}
	if got := waitDone(t, r, job.ID); got.State != StateCanceled || got.Error != "" {
		t.Errorf("job = %+v, want canceled", got)
	}
	if r.Cancel(job.ID) || r.Cancel("nope") {
		t.Error("Cancel of a finished or unknown job returned true")
	}
}

func TestRunnerRecordsFailureWithPartialResult(t *testing.T) {
	r := newRunner(t)
	r.Logger = discardLogger()
	started, _ := r.Start("scan", "lib1", func(context.Context, func(any)) (any, error) {
		return "partial", errors.New("disk on fire")
	})
	job := waitDone(t, r, started.ID)
	if job.State != StateFailed || job.Error != "disk on fire" || job.Result != "partial" {
		t.Errorf("job = %+v", job)
	}
}

func TestRunnerRecoversFromPanic(t *testing.T) {
	r := newRunner(t)
	r.Logger = discardLogger()
	started, _ := r.Start("scan", "lib1", func(context.Context, func(any)) (any, error) {
		panic("kaboom")
	})
	job := waitDone(t, r, started.ID)
	if job.State != StateFailed || !strings.Contains(job.Error, "panicked") || !strings.Contains(job.Error, "kaboom") {
		t.Errorf("job = %+v", job)
	}
	again, err := r.Start("scan", "lib1", func(context.Context, func(any)) (any, error) { return nil, nil })
	if err != nil {
		t.Fatalf("runner unusable after a panic: %v", err)
	}
	if job := waitDone(t, r, again.ID); job.State != StateCompleted {
		t.Errorf("job after panic = %+v", job)
	}
}

func TestRunnerHistory(t *testing.T) {
	r := newRunner(t)
	r.MaxHistory = 2
	quick := func(context.Context, func(any)) (any, error) { return nil, nil }

	// A running job is never forgotten, however old.
	release := make(chan struct{})
	long, _ := r.Start("scan", "long", blocked(release))
	var ids []string
	for _, k := range []string{"a", "b", "c"} {
		job, err := r.Start("scan", k, quick)
		if err != nil {
			t.Fatal(err)
		}
		waitDone(t, r, job.ID)
		ids = append(ids, job.ID)
	}
	if _, ok := r.Get(long.ID); !ok {
		t.Error("running job was forgotten")
	}
	if _, ok := r.Get(ids[0]); ok {
		t.Error("oldest finished job was not forgotten")
	}
	if _, ok := r.Get(ids[2]); !ok {
		t.Error("newest job was forgotten")
	}

	close(release)
	waitDone(t, r, long.ID)
	list := r.List()
	if len(list) != 2 || list[0].ID != ids[2] || list[1].ID != long.ID {
		t.Errorf("List = %+v, want [%s %s]", list, ids[2], long.ID)
	}
}

func TestRunnerListNewestFirst(t *testing.T) {
	r := newRunner(t)
	quick := func(context.Context, func(any)) (any, error) { return nil, nil }
	var ids []string
	for _, k := range []string{"a", "b", "c"} {
		job, _ := r.Start("scan", k, quick)
		waitDone(t, r, job.ID)
		ids = append(ids, job.ID)
	}
	list := r.List()
	if len(list) != 3 || list[0].ID != ids[2] || list[2].ID != ids[0] {
		t.Errorf("List order = %+v, want newest first %v", list, ids)
	}
}

func TestRunnerClose(t *testing.T) {
	r := NewRunner()
	job, _ := r.Start("scan", "lib1", blocked(make(chan struct{})))
	waitFor(t, "job to start", func() bool { j, _ := r.Get(job.ID); return j.Progress == "started" })

	closed := make(chan struct{})
	go func() { r.Close(); close(closed) }()
	select {
	case <-closed:
	case <-time.After(5 * time.Second):
		t.Fatal("Close did not return while a job was running")
	}
	if got, _ := r.Get(job.ID); got.State != StateCanceled {
		t.Errorf("state = %q, want canceled", got.State)
	}
	if _, err := r.Start("scan", "lib1", blocked(nil)); !errors.Is(err, ErrClosed) {
		t.Errorf("Start after Close err = %v, want ErrClosed", err)
	}
}

func TestRunnerOnFinishFiresOncePerFinishedJob(t *testing.T) {
	r := NewRunner()
	r.Logger = discardLogger()
	var (
		mu       sync.Mutex
		finished []Job
	)
	r.OnFinish = func(j Job) {
		mu.Lock()
		defer mu.Unlock()
		finished = append(finished, j)
	}

	completed, _ := r.Start("scan", "a", func(context.Context, func(any)) (any, error) { return "done", nil })
	failed, _ := r.Start("scan", "b", func(context.Context, func(any)) (any, error) {
		return "partial", errors.New("disk on fire")
	})
	canceled, _ := r.Start("scan", "c", blocked(make(chan struct{})))
	waitDone(t, r, completed.ID)
	waitDone(t, r, failed.ID)
	r.Cancel(canceled.ID)
	waitDone(t, r, canceled.ID)
	r.Close() // waits for the hooks too

	mu.Lock()
	defer mu.Unlock()
	if len(finished) != 3 {
		t.Fatalf("OnFinish called %d times, want 3: %+v", len(finished), finished)
	}
	want := map[string]State{completed.ID: StateCompleted, failed.ID: StateFailed, canceled.ID: StateCanceled}
	seen := map[string]bool{}
	for _, j := range finished {
		if seen[j.ID] {
			t.Errorf("OnFinish called twice for job %s", j.ID)
		}
		seen[j.ID] = true
		if j.State != want[j.ID] || j.FinishedAt.IsZero() {
			t.Errorf("OnFinish got %+v, want state %q with a finish time", j, want[j.ID])
		}
		if j.ID == failed.ID && (j.Error != "disk on fire" || j.Result != "partial") {
			t.Errorf("failed job = %+v, want its error and partial result", j)
		}
	}
}

func TestRunnerStartSetsCreatedAt(t *testing.T) {
	r := newRunner(t)
	accepted := time.Date(2026, 10, 28, 12, 0, 0, 0, time.UTC)
	r.now = func() time.Time { return accepted }

	started, err := r.Start("scan", "lib1", func(context.Context, func(any)) (any, error) { return nil, nil })
	if err != nil {
		t.Fatal(err)
	}
	if !started.CreatedAt.Equal(accepted) || !started.StartedAt.Equal(accepted) {
		t.Errorf("Start times = created %v, started %v; want %v", started.CreatedAt, started.StartedAt, accepted)
	}
	if job := waitDone(t, r, started.ID); !job.CreatedAt.Equal(accepted) {
		t.Errorf("finished job created_at = %v, want %v", job.CreatedAt, accepted)
	}
}

func TestJobJSONOmitsStartedAtWhileQueued(t *testing.T) {
	created := time.Date(2026, 10, 28, 12, 0, 0, 0, time.UTC)
	raw, err := json.Marshal(Job{ID: "j1", Kind: "scan", Key: "lib1", State: StateQueued, CreatedAt: created})
	if err != nil {
		t.Fatal(err)
	}
	var body map[string]any
	if err := json.Unmarshal(raw, &body); err != nil {
		t.Fatal(err)
	}
	if body["created_at"] != "2026-10-28T12:00:00Z" {
		t.Errorf("created_at = %v, want the accept time", body["created_at"])
	}
	if _, ok := body["started_at"]; ok {
		t.Errorf("queued job JSON has started_at: %s", raw)
	}

	raw, err = json.Marshal(Job{ID: "j2", State: StateRunning, CreatedAt: created, StartedAt: created})
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(raw), `"started_at":"2026-10-28T12:00:00Z"`) {
		t.Errorf("running job JSON has no started_at: %s", raw)
	}
}

func TestCountQueued(t *testing.T) {
	jobs := []Job{
		{ID: "a", State: StateQueued},
		{ID: "b", State: StateRunning},
		{ID: "c", State: StateQueued},
		{ID: "d", State: StateCompleted},
	}
	if got := CountQueued(jobs); got != 2 {
		t.Errorf("CountQueued = %d, want 2", got)
	}
	if got := CountQueued(nil); got != 0 {
		t.Errorf("CountQueued(nil) = %d, want 0", got)
	}

	r := newRunner(t)
	job, err := r.Start("scan", "lib1", func(context.Context, func(any)) (any, error) { return nil, nil })
	if err != nil {
		t.Fatal(err)
	}
	waitDone(t, r, job.ID)
	if got := CountQueued(r.List()); got != 0 {
		t.Errorf("CountQueued of a runner that starts jobs at once = %d, want 0", got)
	}
}

// gated is a Func that announces its name on started, then waits for a token
// on release (or ctx cancellation). Tests use the channels instead of sleeps.
func gated(name string, started chan<- string, release <-chan struct{}) Func {
	return func(ctx context.Context, _ func(any)) (any, error) {
		started <- name
		select {
		case <-release:
			return name, nil
		case <-ctx.Done():
			return nil, ctx.Err()
		}
	}
}

func recv(t *testing.T, what string, ch <-chan string) string {
	t.Helper()
	select {
	case got := <-ch:
		return got
	case <-time.After(5 * time.Second):
		t.Fatalf("timed out waiting for %s", what)
		return ""
	}
}

func TestRunnerQueuesFIFOWithLimitOne(t *testing.T) {
	r := newRunner(t)
	r.MaxRunningPerKind = 1
	started := make(chan string)
	release := make(chan struct{})

	first, err := r.Start("scan", "a", gated("a", started, release))
	if err != nil {
		t.Fatal(err)
	}
	if first.State != StateRunning || first.StartedAt.IsZero() {
		t.Fatalf("first job = %+v, want running with started_at", first)
	}
	if got := recv(t, "a to start", started); got != "a" {
		t.Fatalf("started %q, want a", got)
	}

	second, err := r.Start("scan", "b", gated("b", started, release))
	if err != nil {
		t.Fatal(err)
	}
	third, err := r.Start("scan", "c", gated("c", started, release))
	if err != nil {
		t.Fatal(err)
	}
	for _, job := range []Job{second, third} {
		if job.State != StateQueued || !job.StartedAt.IsZero() || job.CreatedAt.IsZero() {
			t.Errorf("queued job = %+v, want queued, zero started_at, created_at set", job)
		}
	}

	select {
	case name := <-started:
		t.Fatalf("%s started while the limit was full", name)
	default:
	}

	release <- struct{}{}
	if got := recv(t, "b to start after a", started); got != "b" {
		t.Fatalf("started %q, want b (FIFO)", got)
	}
	if job, _ := r.Get(second.ID); job.State != StateRunning || job.StartedAt.IsZero() {
		t.Errorf("second job after its turn = %+v, want running", job)
	}
	if job, _ := r.Get(third.ID); job.State != StateQueued {
		t.Errorf("third job = %+v, want still queued", job)
	}

	release <- struct{}{}
	if got := recv(t, "c to start after b", started); got != "c" {
		t.Fatalf("started %q, want c (FIFO)", got)
	}
	release <- struct{}{}
	for _, id := range []string{first.ID, second.ID, third.ID} {
		if job := waitDone(t, r, id); job.State != StateCompleted {
			t.Errorf("job %s = %+v", id, job)
		}
	}
}

func TestRunnerQueuesFIFOWithLimitTwo(t *testing.T) {
	r := newRunner(t)
	r.MaxRunningPerKind = 2
	started := make(chan string)
	release := make(chan struct{})

	first, _ := r.Start("scan", "a", gated("a", started, release))
	second, _ := r.Start("scan", "b", gated("b", started, release))
	seen := map[string]bool{recv(t, "a or b to start", started): true, recv(t, "the other to start", started): true}
	if !seen["a"] || !seen["b"] {
		t.Fatalf("started %v, want a and b", seen)
	}

	third, err := r.Start("scan", "c", gated("c", started, release))
	if err != nil {
		t.Fatal(err)
	}
	if third.State != StateQueued || !third.StartedAt.IsZero() {
		t.Fatalf("third job = %+v, want queued", third)
	}
	select {
	case name := <-started:
		t.Fatalf("%s started while both slots were full", name)
	default:
	}

	release <- struct{}{} // one of a or b finishes, freeing a slot for c
	if got := recv(t, "c to start after a slot frees", started); got != "c" {
		t.Fatalf("started %q, want c", got)
	}
	release <- struct{}{}
	release <- struct{}{}
	for _, id := range []string{first.ID, second.ID, third.ID} {
		if job := waitDone(t, r, id); job.State != StateCompleted {
			t.Errorf("job %s = %+v", id, job)
		}
	}
}

func TestRunnerQueuesPerKind(t *testing.T) {
	r := newRunner(t)
	r.MaxRunningPerKind = 1
	started := make(chan string)
	release := make(chan struct{})

	scan, _ := r.Start("scan", "a", gated("a", started, release))
	recv(t, "scan a to start", started)
	queued, _ := r.Start("scan", "b", gated("b", started, release))
	if queued.State != StateQueued {
		t.Fatalf("second scan = %+v, want queued", queued)
	}
	metadata, err := r.Start("metadata", "a", gated("metadata", started, release))
	if err != nil {
		t.Fatal(err)
	}
	if metadata.State != StateRunning {
		t.Errorf("metadata job = %+v, want running: the limit is per kind", metadata)
	}
	if got := recv(t, "metadata to start", started); got != "metadata" {
		t.Fatalf("started %q, want metadata", got)
	}
	_ = scan
}

func TestRunnerQueuedJobCountsAsDuplicate(t *testing.T) {
	r := newRunner(t)
	r.MaxRunningPerKind = 1
	started := make(chan string)
	release := make(chan struct{})

	running, _ := r.Start("scan", "a", gated("a", started, release))
	recv(t, "a to start", started)
	queued, _ := r.Start("scan", "b", gated("b", started, release))

	dup, err := r.Start("scan", "b", gated("dup", started, release))
	if !errors.Is(err, ErrAlreadyRunning) || dup.ID != queued.ID {
		t.Errorf("duplicate while queued = %+v, %v; want queued job %s and ErrAlreadyRunning", dup, err, queued.ID)
	}
	if job, _ := r.Get(queued.ID); job.State != StateQueued {
		t.Errorf("queued job changed state: %+v", job)
	}
	_ = running
}

func TestRunnerCancelQueued(t *testing.T) {
	r := newRunner(t)
	r.MaxRunningPerKind = 1
	started := make(chan string)
	release := make(chan struct{})

	running, _ := r.Start("scan", "a", gated("a", started, release))
	recv(t, "a to start", started)
	queued, _ := r.Start("scan", "b", gated("b", started, release))

	if !r.Cancel(queued.ID) {
		t.Fatal("Cancel of a queued job returned false")
	}
	job, _ := r.Get(queued.ID)
	if job.State != StateCanceled || !job.StartedAt.IsZero() || job.FinishedAt.IsZero() {
		t.Errorf("canceled queued job = %+v, want canceled, zero started_at, finished_at set", job)
	}
	if r.Cancel(queued.ID) {
		t.Error("Cancel of an already canceled job returned true")
	}
	select {
	case name := <-started:
		t.Fatalf("%s started after the queued job was canceled", name)
	default:
	}
	if got, _ := r.Get(running.ID); got.State != StateRunning {
		t.Errorf("running job = %+v, want unaffected", got)
	}

	release <- struct{}{}
	waitDone(t, r, running.ID)
}

func TestRunnerCloseCancelsQueuedWithoutStartingThem(t *testing.T) {
	r := NewRunner()
	r.MaxRunningPerKind = 1
	started := make(chan string)
	release := make(chan struct{})

	running, _ := r.Start("scan", "a", gated("a", started, release))
	recv(t, "a to start", started)
	queued, _ := r.Start("scan", "b", gated("b", started, release))

	closed := make(chan struct{})
	go func() {
		r.Close()
		close(closed)
	}()
	select {
	case <-closed:
	case <-time.After(5 * time.Second):
		t.Fatal("Close did not return")
	}

	select {
	case name := <-started:
		t.Fatalf("%s started during shutdown", name)
	default:
	}
	for _, id := range []string{running.ID, queued.ID} {
		job, ok := r.Get(id)
		if !ok || job.State != StateCanceled || job.FinishedAt.IsZero() {
			t.Errorf("job %s after Close = %+v, %v; want canceled with finished_at", id, job, ok)
		}
	}
	if got, _ := r.Get(queued.ID); !got.StartedAt.IsZero() {
		t.Errorf("queued job was started during shutdown: %+v", got)
	}
	if _, err := r.Start("scan", "c", gated("c", started, release)); !errors.Is(err, ErrClosed) {
		t.Errorf("Start after Close err = %v, want ErrClosed", err)
	}
}

func TestSetMaxRunningPerKindStartsQueuedJobs(t *testing.T) {
	r := NewRunner()
	t.Cleanup(r.Close)
	r.MaxRunningPerKind = 1
	block := make(chan struct{})

	first, err := r.Start("scan", "a", func(context.Context, func(any)) (any, error) {
		<-block
		return nil, nil
	})
	if err != nil {
		t.Fatal(err)
	}
	second, err := r.Start("scan", "b", func(context.Context, func(any)) (any, error) {
		return nil, nil
	})
	if err != nil {
		t.Fatal(err)
	}
	if got, _ := r.Get(second.ID); got.State != StateQueued {
		t.Fatalf("second job state = %s, want queued", got.State)
	}

	r.SetMaxRunningPerKind(2)
	deadline := time.Now().Add(2 * time.Second)
	for {
		got, _ := r.Get(second.ID)
		if got.State != StateQueued {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("queued job did not start after the cap was raised")
		}
		time.Sleep(time.Millisecond)
	}
	close(block)
	if got, _ := r.Get(first.ID); got.ID != first.ID {
		t.Errorf("first job = %+v", got)
	}
}
