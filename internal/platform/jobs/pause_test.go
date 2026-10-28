package jobs

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/api"
)

func TestRunnerPauseRunningFreesSlot(t *testing.T) {
	r := newRunner(t)
	r.MaxRunningPerKind = 1
	started := make(chan string, 4)
	release := make(chan struct{})

	first, err := r.Start("scan", "a", gated("a", started, release))
	if err != nil {
		t.Fatal(err)
	}
	recv(t, "a to start", started)
	second, err := r.Start("scan", "b", gated("b", started, release))
	if err != nil {
		t.Fatal(err)
	}
	if second.State != StateQueued {
		t.Fatalf("second job = %+v, want queued", second)
	}

	if !r.Pause(first.ID) {
		t.Fatal("Pause of a running job returned false")
	}
	if got := recv(t, "b to start after a paused", started); got != "b" {
		t.Fatalf("started %q, want b", got)
	}
	paused, _ := r.Get(first.ID)
	if paused.State != StatePaused || !paused.FinishedAt.IsZero() || paused.StartedAt.IsZero() {
		t.Errorf("paused job = %+v, want paused with started_at and no finished_at", paused)
	}
	page, ok := r.Logs(first.ID, 0, 100)
	if !ok || !hasLogMessage(page, "job paused") {
		t.Errorf("paused job log = %+v, want a paused line", page)
	}

	release <- struct{}{}
	if job := waitDone(t, r, second.ID); job.State != StateCompleted {
		t.Errorf("second job = %+v, want completed", job)
	}
}

func TestRunnerPauseQueued(t *testing.T) {
	r := newRunner(t)
	r.MaxRunningPerKind = 1
	started := make(chan string, 4)
	release := make(chan struct{})

	running, _ := r.Start("scan", "a", gated("a", started, release))
	recv(t, "a to start", started)
	queued, _ := r.Start("scan", "b", gated("b", started, release))

	if !r.Pause(queued.ID) {
		t.Fatal("Pause of a queued job returned false")
	}
	job, _ := r.Get(queued.ID)
	if job.State != StatePaused || !job.StartedAt.IsZero() || !job.FinishedAt.IsZero() {
		t.Errorf("paused queued job = %+v, want paused, zero started_at and finished_at", job)
	}
	if r.Pause(queued.ID) {
		t.Error("Pause of an already paused job returned true")
	}

	release <- struct{}{}
	waitDone(t, r, running.ID)
	select {
	case name := <-started:
		t.Fatalf("%s started while paused", name)
	default:
	}
}

func TestRunnerResumeRequeuesAtTheEnd(t *testing.T) {
	r := newRunner(t)
	r.MaxRunningPerKind = 1
	started := make(chan string, 4)
	release := make(chan struct{})

	first, _ := r.Start("scan", "a", gated("a", started, release))
	recv(t, "a to start", started)
	r.Start("scan", "b", gated("b", started, release))

	if !r.Pause(first.ID) {
		t.Fatal("Pause returned false")
	}
	if got := recv(t, "b to start after a paused", started); got != "b" {
		t.Fatalf("started %q, want b", got)
	}
	firstStart, _ := r.Get(first.ID)

	if !r.Resume(first.ID) {
		t.Fatal("Resume of a paused job returned false")
	}
	queued, _ := r.Get(first.ID)
	if queued.State != StateQueued || !queued.FinishedAt.IsZero() {
		t.Fatalf("resumed job = %+v, want queued with no finished_at", queued)
	}
	select {
	case name := <-started:
		t.Fatalf("%s started beside b, but should wait at the end of the queue", name)
	default:
	}

	release <- struct{}{} // b finishes and the resumed a starts
	if got := recv(t, "a to start again", started); got != "a" {
		t.Fatalf("started %q, want a", got)
	}
	running, _ := r.Get(first.ID)
	if running.State != StateRunning || !running.StartedAt.Equal(firstStart.StartedAt) {
		t.Errorf("resumed running job = %+v, want the first started_at %v", running, firstStart.StartedAt)
	}
	page, _ := r.Logs(first.ID, 0, 100)
	if !hasLogMessage(page, "job resumed") {
		t.Errorf("resumed job log = %+v, want a resumed line", page)
	}

	release <- struct{}{}
	if job := waitDone(t, r, first.ID); job.State != StateCompleted {
		t.Errorf("resumed job = %+v, want completed", job)
	}
}

func TestRunnerResumeWithFreeSlotStartsAtOnce(t *testing.T) {
	r := newRunner(t)
	r.MaxRunningPerKind = 1
	started := make(chan string, 4)
	release := make(chan struct{})

	job, _ := r.Start("scan", "a", gated("a", started, release))
	recv(t, "a to start", started)
	first, _ := r.Get(job.ID)
	if !r.Pause(job.ID) {
		t.Fatal("Pause returned false")
	}
	waitFor(t, "job to pause", func() bool {
		j, _ := r.Get(job.ID)
		return j.State == StatePaused
	})
	if !r.Resume(job.ID) {
		t.Fatal("Resume returned false")
	}
	if got := recv(t, "a to resume", started); got != "a" {
		t.Fatalf("started %q, want a", got)
	}
	got, _ := r.Get(job.ID)
	if got.State != StateRunning || !got.StartedAt.Equal(first.StartedAt) || !got.FinishedAt.IsZero() {
		t.Errorf("resumed job = %+v, want running with the first started_at", got)
	}
	release <- struct{}{}
	waitDone(t, r, job.ID)
}

func TestRunnerCancelPaused(t *testing.T) {
	r := newRunner(t)
	r.MaxRunningPerKind = 1
	started := make(chan string, 4)
	release := make(chan struct{})

	job, _ := r.Start("scan", "a", gated("a", started, release))
	recv(t, "a to start", started)
	r.Pause(job.ID)
	waitFor(t, "job to pause", func() bool {
		j, _ := r.Get(job.ID)
		return j.State == StatePaused
	})

	if !r.Cancel(job.ID) {
		t.Fatal("Cancel of a paused job returned false")
	}
	got, _ := r.Get(job.ID)
	if got.State != StateCanceled || got.FinishedAt.IsZero() {
		t.Errorf("canceled parked job = %+v, want canceled with finished_at", got)
	}
	if r.Cancel(job.ID) {
		t.Error("Cancel of a canceled job returned true")
	}
	if _, err := r.Start("scan", "a", gated("a", started, release)); err != nil {
		t.Errorf("Start after canceling a paused job = %v", err)
	}
}

func TestRunnerPausedJobCountsAsDuplicate(t *testing.T) {
	r := newRunner(t)
	started := make(chan string, 4)
	release := make(chan struct{})

	job, _ := r.Start("scan", "a", gated("a", started, release))
	recv(t, "a to start", started)
	r.Pause(job.ID)
	waitFor(t, "job to pause", func() bool {
		j, _ := r.Get(job.ID)
		return j.State == StatePaused
	})

	dup, err := r.Start("scan", "a", gated("dup", started, release))
	if !errors.Is(err, ErrAlreadyRunning) || dup.ID != job.ID {
		t.Errorf("duplicate Start = %+v, %v; want paused job %s", dup, err, job.ID)
	}
	if _, err := r.Start("scan", "b", gated("b", started, release)); err != nil {
		t.Errorf("same kind, other key while paused: %v", err)
	}
}

func TestRunnerCloseCancelsPaused(t *testing.T) {
	r := NewRunner()
	r.MaxRunningPerKind = 1
	started := make(chan string, 4)
	release := make(chan struct{})

	first, _ := r.Start("scan", "a", gated("a", started, release))
	recv(t, "a to start", started)
	second, _ := r.Start("scan", "b", gated("b", started, release))
	r.Pause(second.ID)
	r.Pause(first.ID)
	waitFor(t, "both jobs to pause", func() bool {
		a, _ := r.Get(first.ID)
		b, _ := r.Get(second.ID)
		return a.State == StatePaused && b.State == StatePaused
	})

	r.Close()
	for _, id := range []string{first.ID, second.ID} {
		job, ok := r.Get(id)
		if !ok || job.State != StateCanceled || job.FinishedAt.IsZero() {
			t.Errorf("job %s after Close = %+v, %v; want canceled with finished_at", id, job, ok)
		}
	}
	select {
	case name := <-started:
		t.Fatalf("%s started during shutdown", name)
	default:
	}
}

func TestRunnerPauseDoesNotCallOnFinish(t *testing.T) {
	r := NewRunner()
	r.MaxRunningPerKind = 1
	started := make(chan string, 4)
	release := make(chan struct{})
	var (
		mu       sync.Mutex
		finished []Job
	)
	r.OnFinish = func(j Job) {
		mu.Lock()
		defer mu.Unlock()
		finished = append(finished, j)
	}

	job, _ := r.Start("scan", "a", gated("a", started, release))
	recv(t, "a to start", started)
	r.Pause(job.ID)
	waitFor(t, "job to pause", func() bool {
		j, _ := r.Get(job.ID)
		return j.State == StatePaused
	})
	mu.Lock()
	if len(finished) != 0 {
		t.Errorf("OnFinish fired for a pause: %+v", finished)
	}
	mu.Unlock()

	if !r.Resume(job.ID) {
		t.Fatal("Resume returned false")
	}
	recv(t, "a to resume", started)
	release <- struct{}{}
	waitDone(t, r, job.ID)
	r.Close()
	mu.Lock()
	defer mu.Unlock()
	if len(finished) != 1 || finished[0].State != StateCompleted {
		t.Errorf("OnFinish after resume = %+v, want one completed job", finished)
	}
}

func TestRunnerCancelWinsOverPauseInProgress(t *testing.T) {
	r := newRunner(t)
	started := make(chan struct{})
	canceled := make(chan struct{})
	release := make(chan struct{})
	job, err := r.Start("scan", "a", func(ctx context.Context, _ func(any)) (any, error) {
		close(started)
		<-ctx.Done()
		close(canceled)
		<-release
		return nil, ctx.Err()
	})
	if err != nil {
		t.Fatal(err)
	}
	<-started

	if !r.Pause(job.ID) {
		t.Fatal("Pause returned false")
	}
	<-canceled // the pause canceled the context, but the job has not returned yet
	if !r.Cancel(job.ID) {
		t.Fatal("Cancel while pausing returned false")
	}
	close(release)

	if got := waitDone(t, r, job.ID); got.State != StateCanceled || got.FinishedAt.IsZero() {
		t.Errorf("job = %+v, want canceled with finished_at, not paused", got)
	}
}

func TestRunnerPauseCanBeCanceledByClose(t *testing.T) {
	r := NewRunner()
	started := make(chan struct{})
	canceled := make(chan struct{})
	release := make(chan struct{})
	job, _ := r.Start("scan", "a", func(ctx context.Context, _ func(any)) (any, error) {
		close(started)
		<-ctx.Done()
		close(canceled)
		<-release
		return nil, ctx.Err()
	})
	<-started
	r.Pause(job.ID)
	<-canceled

	closed := make(chan struct{})
	go func() {
		r.Close()
		close(closed)
	}()
	// Give Close time to set closed before the function returns. The function
	// is still blocked, so this is ordering, not a timing assumption.
	waitFor(t, "runner to close", func() bool {
		r.mu.Lock()
		defer r.mu.Unlock()
		return r.closed
	})
	close(release)
	select {
	case <-closed:
	case <-time.After(5 * time.Second):
		t.Fatal("Close did not return")
	}
	if got, _ := r.Get(job.ID); got.State != StateCanceled || got.FinishedAt.IsZero() {
		t.Errorf("job after Close = %+v, want canceled with finished_at", got)
	}
}

func TestCountPaused(t *testing.T) {
	jobs := []Job{
		{ID: "a", State: StatePaused},
		{ID: "b", State: StateRunning},
		{ID: "c", State: StatePaused},
		{ID: "d", State: StateQueued},
	}
	if got := CountPaused(jobs); got != 2 {
		t.Errorf("CountPaused = %d, want 2", got)
	}
	if got := CountPaused(nil); got != 0 {
		t.Errorf("CountPaused(nil) = %d, want 0", got)
	}
}

func TestJobPauseResumeEndpoints(t *testing.T) {
	r := newRunner(t)
	mux := api.NewMux()
	r.Routes(mux)

	started := make(chan string, 4)
	release := make(chan struct{})
	job, err := r.Start("scan", "a", gated("a", started, release))
	if err != nil {
		t.Fatal(err)
	}
	recv(t, "a to start", started)

	status, body, _ := post(t, mux, "/api/v1/jobs/"+job.ID+"/pause")
	if status != http.StatusAccepted || body["id"] != job.ID || body["state"] != "running" {
		t.Errorf("pause = %d %v, want 202 with the running job", status, body)
	}
	waitFor(t, "job to pause", func() bool {
		j, _ := r.Get(job.ID)
		return j.State == StatePaused
	})

	status, body, _ = post(t, mux, "/api/v1/jobs/unknown/pause")
	if status != http.StatusNotFound || errorCode(body) != "not_found" {
		t.Errorf("pause unknown = %d %v, want 404 not_found", status, body)
	}
	status, body, _ = post(t, mux, "/api/v1/jobs/"+job.ID+"/pause")
	if status != http.StatusConflict || errorCode(body) != "not_running" {
		t.Errorf("pause while paused = %d %v, want 409 not_running", status, body)
	}

	status, body, _ = post(t, mux, "/api/v1/jobs/"+job.ID+"/resume")
	if status != http.StatusAccepted || body["id"] != job.ID || body["state"] != "paused" {
		t.Errorf("resume = %d %v, want 202 with the paused job", status, body)
	}
	recv(t, "a to resume", started)
	status, body, _ = post(t, mux, "/api/v1/jobs/"+job.ID+"/resume")
	if status != http.StatusConflict || errorCode(body) != "not_paused" {
		t.Errorf("resume while running = %d %v, want 409 not_paused", status, body)
	}
	status, body, _ = post(t, mux, "/api/v1/jobs/unknown/resume")
	if status != http.StatusNotFound || errorCode(body) != "not_found" {
		t.Errorf("resume unknown = %d %v, want 404 not_found", status, body)
	}

	release <- struct{}{}
	waitDone(t, r, job.ID)
	status, body, _ = post(t, mux, "/api/v1/jobs/"+job.ID+"/pause")
	if status != http.StatusConflict || errorCode(body) != "not_running" {
		t.Errorf("pause of a finished job = %d %v, want 409 not_running", status, body)
	}
}

func post(t *testing.T, mux http.Handler, path string) (int, map[string]any, string) {
	t.Helper()
	rec := httptest.NewRecorder()
	mux.ServeHTTP(rec, httptest.NewRequest("POST", path, nil))
	var body map[string]any
	if rec.Body.Len() > 0 {
		if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil {
			t.Fatalf("POST %s: %v: %s", path, err, rec.Body)
		}
	}
	return rec.Code, body, rec.Body.String()
}

func errorCode(body map[string]any) string {
	err, _ := body["error"].(map[string]any)
	code, _ := err["code"].(string)
	return code
}

func hasLogMessage(page LogPage, want string) bool {
	for _, e := range page.Items {
		if strings.Contains(e.Message, want) {
			return true
		}
	}
	return false
}
