package tasks_test

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"sync"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/db"
	"github.com/kownip/moss/internal/platform/db/dbtest"
	"github.com/kownip/moss/internal/platform/tasks"
)

// The tests run against whichever driver dbtest selects: in-memory SQLite by
// default, or Postgres when MOSS_TEST_POSTGRES_DSN is set.

type fixture struct {
	t     *testing.T
	ctx   context.Context
	db    *sql.DB
	store *tasks.Store
	now   time.Time
}

func newFixture(t *testing.T) *fixture {
	t.Helper()
	f := &fixture{t: t, ctx: context.Background(), db: dbtest.Open(t), now: time.UnixMilli(1_700_000_000_000)}
	f.store = tasks.NewStore(f.db)
	f.store.SetClock(func() time.Time { return f.now })
	t.Cleanup(f.checkCounters)
	return f
}

func (f *fixture) advance(d time.Duration) { f.now = f.now.Add(d) }

// checkCounters asserts the counter invariants for every job: tasks_total is
// tasks_done plus the stored task rows, tasks_failed is the failed rows.
func (f *fixture) checkCounters() {
	f.t.Helper()
	rows, err := f.db.Query(db.Rebind(f.db, "SELECT j.id, j.tasks_total, j.tasks_done, j.tasks_failed, "+
		"(SELECT COUNT(*) FROM tasks WHERE job_id = j.id), "+
		"(SELECT COUNT(*) FROM tasks WHERE job_id = j.id AND state = 'failed') FROM jobs j"))
	if err != nil {
		f.t.Fatal(err)
	}
	defer rows.Close()
	for rows.Next() {
		var id string
		var total, done, failed, stored, storedFailed int
		if err := rows.Scan(&id, &total, &done, &failed, &stored, &storedFailed); err != nil {
			f.t.Fatal(err)
		}
		if total != done+stored {
			f.t.Errorf("job %s: total %d != done %d + stored %d", id, total, done, stored)
		}
		if failed != storedFailed {
			f.t.Errorf("job %s: failed %d != stored failed %d", id, failed, storedFailed)
		}
	}
}

func (f *fixture) job(nj tasks.NewJob, seed ...tasks.NewTask) tasks.Job {
	f.t.Helper()
	j, _, err := f.store.InsertJob(f.ctx, nj, seed...)
	if err != nil {
		f.t.Fatal(err)
	}
	return j
}

func (f *fixture) getJob(id string) tasks.Job {
	f.t.Helper()
	j, err := f.store.GetJob(f.ctx, id)
	if err != nil {
		f.t.Fatal(err)
	}
	return j
}

func (f *fixture) pending() map[string]tasks.PendingTask {
	f.t.Helper()
	list, err := f.store.ListPending(f.ctx)
	if err != nil {
		f.t.Fatal(err)
	}
	out := map[string]tasks.PendingTask{}
	for _, p := range list {
		out[p.Kind+"/"+p.Key] = p
	}
	return out
}

func (f *fixture) claim(id string) tasks.Task {
	f.t.Helper()
	task, ok, err := f.store.Claim(f.ctx, id)
	if err != nil || !ok {
		f.t.Fatalf("claim %s: ok=%v err=%v", id, ok, err)
	}
	return task
}

func (f *fixture) taskByKey(kind, key string) tasks.Task {
	f.t.Helper()
	var id string
	err := f.db.QueryRow(db.Rebind(f.db, "SELECT id FROM tasks WHERE kind = ? AND key = ? ORDER BY created_at DESC"), kind, key).Scan(&id)
	if err != nil {
		f.t.Fatalf("task %s/%s: %v", kind, key, err)
	}
	task, err := f.store.GetTask(f.ctx, id)
	if err != nil {
		f.t.Fatal(err)
	}
	return task
}

// snapshotTask reads a task row's state and priority straight from the table,
// tolerating the row's absence (a succeeded task is deleted).
func snapshotTask(t *testing.T, f *fixture, kind, key string) (state tasks.TaskState, priority tasks.Priority) {
	t.Helper()
	var s string
	var p tasks.Priority
	err := f.db.QueryRow(db.Rebind(f.db, "SELECT state, priority FROM tasks WHERE kind = ? AND key = ?"), kind, key).Scan(&s, &p)
	if errors.Is(err, sql.ErrNoRows) {
		return "", -1
	}
	if err != nil {
		t.Fatalf("snapshot %s/%s: %v", kind, key, err)
	}
	return tasks.TaskState(s), p
}

func probe(key string) tasks.NewTask {
	return tasks.NewTask{Kind: "probe", Key: key, Payload: json.RawMessage(`{"file":"` + key + `"}`)}
}

func scan(key string, p tasks.Priority) tasks.NewJob {
	return tasks.NewJob{Kind: "scan", Key: key, Priority: p}
}

func TestInsertJobSeedsTasksAndCounts(t *testing.T) {
	f := newFixture(t)
	j, res, err := f.store.InsertJob(f.ctx, tasks.NewJob{
		Kind: "scan", Key: "lib1", Priority: tasks.PriorityNormal, CreatedBy: "u1", Params: json.RawMessage(`{"force":true}`),
	}, probe("a"), probe("b"), probe("a"))
	if err != nil {
		t.Fatal(err)
	}
	if res.Added != 2 || res.Covered != 1 || len(res.Pending) != 2 {
		t.Errorf("result = %+v, want 2 added, 1 covered", res)
	}
	if j.State != tasks.JobQueued || j.TasksTotal != 2 || j.CreatedBy != "u1" || string(j.Params) != `{"force":true}` {
		t.Errorf("job = %+v", j)
	}
	if !j.StartedAt.IsZero() || !j.FinishedAt.IsZero() {
		t.Errorf("new job has start or finish time: %+v", j)
	}
	for _, p := range f.pending() {
		if p.JobID != j.ID || p.Priority != tasks.PriorityNormal {
			t.Errorf("pending task = %+v", p)
		}
	}

	// A second active job with the same kind and key is refused and returned.
	again, _, err := f.store.InsertJob(f.ctx, scan("lib1", tasks.PriorityRequested), probe("c"))
	if !errors.Is(err, tasks.ErrJobActive) || again.ID != j.ID {
		t.Fatalf("second insert: job %q err %v, want %q and ErrJobActive", again.ID, err, j.ID)
	}
	if _, ok := f.pending()["probe/c"]; ok {
		t.Error("refused insert left a task behind")
	}
	if got, ok, err := f.store.ActiveJob(f.ctx, "scan", "lib1"); err != nil || !ok || got.ID != j.ID {
		t.Errorf("ActiveJob = %v %v %v", got.ID, ok, err)
	}
}

func TestPartialUniqueIndexes(t *testing.T) {
	f := newFixture(t)
	insertJob := func(id, state string) error {
		_, err := f.db.Exec(db.Rebind(f.db, "INSERT INTO jobs (id, kind, key, priority, state, created_at) VALUES (?, 'scan', 'k', 2, ?, 1)"), id, state)
		return err
	}
	insertTask := func(id, state string) error {
		_, err := f.db.Exec(db.Rebind(f.db, "INSERT INTO tasks (id, kind, key, payload, priority, state, run_after, created_at) "+
			"VALUES (?, 'probe', 'k', '{}', 2, ?, 1, 1)"), id, state)
		return err
	}

	// Finished jobs and failed or canceled tasks do not hold the key.
	for i, state := range []string{"completed", "failed", "canceled", "completed"} {
		if err := insertJob(fmt.Sprint("done", i), state); err != nil {
			t.Fatalf("finished job %d: %v", i, err)
		}
	}
	if err := insertJob("a1", "paused"); err != nil {
		t.Fatal(err)
	}
	for _, state := range []string{"queued", "running", "paused"} {
		if err := insertJob("dup-"+state, state); err == nil {
			t.Errorf("a second %s job was accepted", state)
		}
	}

	for i, state := range []string{"failed", "canceled", "failed"} {
		if err := insertTask(fmt.Sprint("t", i), state); err != nil {
			t.Fatalf("finished task %d: %v", i, err)
		}
	}
	if err := insertTask("live", "running"); err != nil {
		t.Fatal(err)
	}
	for _, state := range []string{"pending", "running"} {
		if err := insertTask("dup-"+state, state); err == nil {
			t.Errorf("a second live task (%s) was accepted", state)
		}
	}
}

func TestEnqueueDedupMovesUpNeverDown(t *testing.T) {
	f := newFixture(t)
	timed := f.job(scan("lib1", tasks.PriorityNormal), probe("a"), probe("b"), probe("c"))
	admin := f.job(tasks.NewJob{Kind: "scan", Key: "lib2", Priority: tasks.PriorityRequested})

	// The admin job finds a, b and a new file d; b is running.
	b := f.pending()["probe/b"]
	f.claim(b.ID)
	res, err := f.store.Enqueue(f.ctx, admin.ID, probe("a"), probe("b"), probe("d"))
	if err != nil {
		t.Fatal(err)
	}
	if res.Added != 1 || res.Moved != 1 || res.Covered != 1 || len(res.Pending) != 2 {
		t.Fatalf("result = %+v, want 1 added, 1 moved, 1 covered", res)
	}
	pend := f.pending()
	if pend["probe/a"].JobID != admin.ID || pend["probe/a"].Priority != tasks.PriorityRequested {
		t.Errorf("a = %+v, want in admin job at requested", pend["probe/a"])
	}
	if got := f.taskByKey("probe", "b"); got.JobID != timed.ID || got.State != tasks.TaskRunning {
		t.Errorf("running b moved or changed: %+v", got)
	}
	if tj, aj := f.getJob(timed.ID), f.getJob(admin.ID); tj.TasksTotal != 2 || aj.TasksTotal != 2 {
		t.Errorf("totals timed %d admin %d, want 2 and 2", tj.TasksTotal, aj.TasksTotal)
	}

	// A lower-level job finding a task in the admin job leaves it there.
	low := f.job(tasks.NewJob{Kind: "scan", Key: "lib3", Priority: tasks.PriorityBackground})
	res, err = f.store.Enqueue(f.ctx, low.ID, probe("a"), probe("c"))
	if err != nil {
		t.Fatal(err)
	}
	if res.Moved != 0 || res.Covered != 2 {
		t.Errorf("lower job result = %+v, want both covered", res)
	}
	if got := f.pending()["probe/a"]; got.JobID != admin.ID || got.Priority != tasks.PriorityRequested {
		t.Errorf("a moved down: %+v", got)
	}
	if f.getJob(low.ID).TasksTotal != 0 {
		t.Error("lower job counted tasks it did not take")
	}

	// A standalone task at a higher level raises a job's task but leaves it there.
	res, err = f.store.EnqueueStandalone(f.ctx, tasks.PriorityRequested, probe("c"))
	if err != nil || res.Moved != 1 {
		t.Fatalf("standalone: %+v %v", res, err)
	}
	if got := f.pending()["probe/c"]; got.JobID != timed.ID || got.Priority != tasks.PriorityRequested {
		t.Errorf("c = %+v, want raised in its own job", got)
	}
	if f.getJob(timed.ID).TasksTotal != 2 {
		t.Error("standalone raise changed job counters")
	}
}

func TestEnqueueStandaloneIntoJobMovesWithoutOldJob(t *testing.T) {
	f := newFixture(t)
	if _, err := f.store.EnqueueStandalone(f.ctx, tasks.PriorityBackground, probe("a")); err != nil {
		t.Fatal(err)
	}
	j := f.job(scan("lib1", tasks.PriorityNormal))
	res, err := f.store.Enqueue(f.ctx, j.ID, probe("a"))
	if err != nil || res.Moved != 1 {
		t.Fatalf("%+v %v", res, err)
	}
	if got := f.pending()["probe/a"]; got.JobID != j.ID || got.Priority != tasks.PriorityNormal {
		t.Errorf("a = %+v", got)
	}
	if f.getJob(j.ID).TasksTotal != 1 {
		t.Error("job did not count the task it took")
	}
}

func TestEnqueueSkipIfFailed(t *testing.T) {
	f := newFixture(t)
	j := f.job(scan("lib1", tasks.PriorityNormal), probe("a"))
	f.claim(f.pending()["probe/a"].ID)
	if err := f.store.Fail(f.ctx, f.taskByKey("probe", "a").ID, tasks.FailSpec{Err: "bad file"}); err != nil {
		t.Fatal(err)
	}

	skip := probe("a")
	skip.SkipIfFailed = true
	res, err := f.store.Enqueue(f.ctx, f.job(scan("lib2", tasks.PriorityNormal)).ID, skip, probe("b"))
	if err != nil {
		t.Fatal(err)
	}
	if res.Skipped != 1 || res.Added != 1 {
		t.Errorf("result = %+v, want 1 skipped, 1 added", res)
	}
	// Without the flag the failed row does not block a new task.
	res, err = f.store.EnqueueStandalone(f.ctx, tasks.PriorityNormal, probe("a"))
	if err != nil || res.Added != 1 {
		t.Errorf("without flag: %+v %v", res, err)
	}
	_ = j
}

func TestEnqueueIntoFinishedJob(t *testing.T) {
	f := newFixture(t)
	j := f.job(scan("lib1", tasks.PriorityNormal))
	if _, err := f.store.CancelJob(f.ctx, j.ID); err != nil {
		t.Fatal(err)
	}
	if _, err := f.store.Enqueue(f.ctx, j.ID, probe("a")); !errors.Is(err, tasks.ErrJobInactive) {
		t.Errorf("enqueue into canceled job: %v", err)
	}
	if _, err := f.store.Enqueue(f.ctx, "missing", probe("a")); !errors.Is(err, tasks.ErrNotFound) {
		t.Errorf("enqueue into missing job: %v", err)
	}
}

func TestClaimAndSucceed(t *testing.T) {
	f := newFixture(t)
	j := f.job(scan("lib1", tasks.PriorityNormal), probe("a"), probe("b"))
	a, b := f.pending()["probe/a"], f.pending()["probe/b"]

	f.advance(time.Second)
	got := f.claim(a.ID)
	if got.State != tasks.TaskRunning || string(got.Payload) != `{"file":"a"}` || got.StartedAt.IsZero() {
		t.Errorf("claimed = %+v", got)
	}
	if _, ok, err := f.store.Claim(f.ctx, a.ID); err != nil || ok {
		t.Errorf("second claim ok=%v err=%v, want not ok", ok, err)
	}
	if jj := f.getJob(j.ID); jj.State != tasks.JobRunning || !jj.StartedAt.Equal(f.now) {
		t.Errorf("job after claim = %+v", jj)
	}

	if err := f.store.Succeed(f.ctx, a.ID); err != nil {
		t.Fatal(err)
	}
	if _, err := f.store.GetTask(f.ctx, a.ID); !errors.Is(err, tasks.ErrNotFound) {
		t.Errorf("succeeded task still stored: %v", err)
	}
	if jj := f.getJob(j.ID); jj.TasksDone != 1 || jj.State != tasks.JobRunning {
		t.Errorf("job = %+v, want 1 done, running", jj)
	}
	if err := f.store.Succeed(f.ctx, a.ID); !errors.Is(err, tasks.ErrNotFound) {
		t.Errorf("second succeed: %v", err)
	}
	if err := f.store.Succeed(f.ctx, b.ID); !errors.Is(err, tasks.ErrNotRunning) {
		t.Errorf("succeed of pending task: %v", err)
	}

	f.advance(time.Second)
	f.claim(b.ID)
	if err := f.store.Succeed(f.ctx, b.ID); err != nil {
		t.Fatal(err)
	}
	if jj := f.getJob(j.ID); jj.State != tasks.JobCompleted || jj.TasksDone != 2 || jj.TasksTotal != 2 || !jj.FinishedAt.Equal(f.now) {
		t.Errorf("job = %+v, want completed 2/2", jj)
	}
	// The job released its key.
	if _, ok, _ := f.store.ActiveJob(f.ctx, "scan", "lib1"); ok {
		t.Error("completed job is still active")
	}
	f.job(scan("lib1", tasks.PriorityNormal))
}

func TestClaimRefusedForPausedAndEndedJobs(t *testing.T) {
	f := newFixture(t)
	j := f.job(scan("lib1", tasks.PriorityNormal), probe("a"), probe("b"))
	a := f.pending()["probe/a"]

	if pj, err := f.store.PauseJob(f.ctx, j.ID); err != nil || pj.State != tasks.JobPaused {
		t.Fatalf("pause: %+v %v", pj, err)
	}
	if _, ok, _ := f.store.Claim(f.ctx, a.ID); ok {
		t.Error("claimed a task of a paused job")
	}
	if pj, err := f.store.PauseJob(f.ctx, j.ID); err != nil || pj.State != tasks.JobPaused {
		t.Errorf("second pause: %+v %v", pj, err)
	}
	// Never started, so resume goes back to queued.
	if rj, err := f.store.ResumeJob(f.ctx, j.ID); err != nil || rj.State != tasks.JobQueued {
		t.Fatalf("resume: %+v %v", rj, err)
	}
	f.claim(a.ID)
	if _, err := f.store.PauseJob(f.ctx, j.ID); err != nil {
		t.Fatal(err)
	}
	if rj, err := f.store.ResumeJob(f.ctx, j.ID); err != nil || rj.State != tasks.JobRunning {
		t.Fatalf("resume of started job: %+v %v", rj, err)
	}

	if _, err := f.store.CancelJob(f.ctx, j.ID); err != nil {
		t.Fatal(err)
	}
	if _, err := f.store.PauseJob(f.ctx, j.ID); !errors.Is(err, tasks.ErrJobInactive) {
		t.Errorf("pause of canceled job: %v", err)
	}
	if _, ok, _ := f.store.Claim(f.ctx, f.pending()["probe/b"].ID); ok {
		t.Error("claimed a task of a canceled job")
	}
}

func TestRetryAndFail(t *testing.T) {
	f := newFixture(t)
	j := f.job(scan("lib1", tasks.PriorityNormal), probe("a"))
	id := f.pending()["probe/a"].ID

	f.claim(id)
	runAfter := f.now.Add(time.Minute)
	if err := f.store.Retry(f.ctx, id, "timeout", runAfter); err != nil {
		t.Fatal(err)
	}
	got, _ := f.store.GetTask(f.ctx, id)
	if got.State != tasks.TaskPending || got.Attempts != 1 || got.LastError != "timeout" || !got.RunAfter.Equal(runAfter) || !got.StartedAt.IsZero() {
		t.Errorf("after retry = %+v", got)
	}
	if p := f.pending()["probe/a"]; !p.RunAfter.Equal(runAfter) {
		t.Errorf("index entry run_after = %v", p.RunAfter)
	}

	f.advance(time.Minute)
	f.claim(id)
	retryAt := f.now.Add(24 * time.Hour)
	if err := f.store.Fail(f.ctx, id, tasks.FailSpec{Err: "bad header", RetryAt: retryAt}); err != nil {
		t.Fatal(err)
	}
	got, _ = f.store.GetTask(f.ctx, id)
	if got.State != tasks.TaskFailed || got.Attempts != 2 || got.LastError != "bad header" || !got.RetryAt.Equal(retryAt) || !got.FinishedAt.Equal(f.now) {
		t.Errorf("after fail = %+v", got)
	}
	jj := f.getJob(j.ID)
	if jj.State != tasks.JobCompleted || jj.TasksFailed != 1 || jj.TasksTotal != 1 || jj.TasksDone != 0 {
		t.Errorf("job = %+v, want completed with 1 failed", jj)
	}
	if list, err := f.store.JobTasks(f.ctx, j.ID, tasks.TaskFailed, 10); err != nil || len(list) != 1 {
		t.Errorf("JobTasks = %v %v", list, err)
	}

	// Not due yet; due a day later.
	if due, _ := f.store.DueRetries(f.ctx, 0); len(due) != 0 {
		t.Errorf("due too early: %v", due)
	}
	if at, ok, err := f.store.NextRetry(f.ctx); err != nil || !ok || !at.Equal(retryAt) {
		t.Errorf("NextRetry = %v %v %v", at, ok, err)
	}
	f.advance(24 * time.Hour)
	due, err := f.store.DueRetries(f.ctx, 0)
	if err != nil || len(due) != 1 || due[0].ID != id {
		t.Fatalf("due = %v %v", due, err)
	}

	// The idle retry keeps attempts, counts the retry, and uncounts the failure.
	ok, err := f.store.RetryFailed(f.ctx, id, tasks.PriorityIdle, true)
	if err != nil || !ok {
		t.Fatalf("RetryFailed = %v %v", ok, err)
	}
	got, _ = f.store.GetTask(f.ctx, id)
	if got.State != tasks.TaskPending || got.Priority != tasks.PriorityIdle || got.Attempts != 2 || got.IdleRetries != 1 || !got.RetryAt.IsZero() {
		t.Errorf("after idle retry = %+v", got)
	}
	if jj := f.getJob(j.ID); jj.TasksFailed != 0 {
		t.Errorf("tasks_failed = %d, want 0", jj.TasksFailed)
	}
	if _, err := f.store.RetryFailed(f.ctx, id, tasks.PriorityIdle, true); !errors.Is(err, tasks.ErrNotFailed) {
		t.Errorf("retry of pending task: %v", err)
	}

	// It succeeds this time: the job counts it as done, and stays completed.
	f.claim(id)
	if err := f.store.Succeed(f.ctx, id); err != nil {
		t.Fatal(err)
	}
	if jj := f.getJob(j.ID); jj.TasksDone != 1 || jj.State != tasks.JobCompleted {
		t.Errorf("job = %+v", jj)
	}
}

func TestManualRetryResetsAndSupersededRetry(t *testing.T) {
	f := newFixture(t)
	f.job(scan("lib1", tasks.PriorityNormal), probe("a"))
	id := f.pending()["probe/a"].ID
	f.claim(id)
	if err := f.store.Fail(f.ctx, id, tasks.FailSpec{Err: "x", RetryAt: f.now.Add(time.Hour)}); err != nil {
		t.Fatal(err)
	}

	// A new task for the same key appears (a kind without SkipIfFailed).
	f.advance(time.Second)
	if _, err := f.store.EnqueueStandalone(f.ctx, tasks.PriorityNormal, probe("a")); err != nil {
		t.Fatal(err)
	}
	ok, err := f.store.RetryFailed(f.ctx, id, tasks.PriorityRequested, false)
	if err != nil || ok {
		t.Fatalf("retry with a live twin = %v %v, want not requeued", ok, err)
	}
	if got, _ := f.store.GetTask(f.ctx, id); got.State != tasks.TaskFailed || !got.RetryAt.IsZero() {
		t.Errorf("superseded task = %+v, want failed with no retry", got)
	}
	f.checkCounters()

	// Without the twin, an admin retry resets attempts and runs at the given level.
	newTwin := f.taskByKey("probe", "a")
	if newTwin.ID == id {
		t.Fatal("expected a separate twin task")
	}
	f.claim(newTwin.ID)
	if err := f.store.CancelTask(f.ctx, newTwin.ID); err != nil {
		t.Fatal(err)
	}
	ok, err = f.store.RetryFailed(f.ctx, id, tasks.PriorityRequested, false)
	if err != nil || !ok {
		t.Fatalf("manual retry = %v %v", ok, err)
	}
	got, _ := f.store.GetTask(f.ctx, id)
	if got.State != tasks.TaskPending || got.Priority != tasks.PriorityRequested || got.Attempts != 0 || got.IdleRetries != 0 {
		t.Errorf("after manual retry = %+v", got)
	}
}

func TestFailFatal(t *testing.T) {
	f := newFixture(t)
	j := f.job(scan("lib1", tasks.PriorityNormal), probe("a"), probe("b"), probe("c"))
	a, b := f.pending()["probe/a"].ID, f.pending()["probe/b"].ID
	f.claim(a)
	f.claim(b)

	c, err := f.store.FailFatal(f.ctx, a, "root missing")
	if err != nil {
		t.Fatal(err)
	}
	if c.Canceled != 1 || len(c.Running) != 1 || c.Running[0] != b {
		t.Errorf("cancellation = %+v, want 1 canceled and [%s] running", c, b)
	}
	jj := f.getJob(j.ID)
	if jj.State != tasks.JobFailed || jj.Error != "root missing" || jj.TasksFailed != 1 || jj.FinishedAt.IsZero() {
		t.Errorf("job = %+v", jj)
	}
	if got := f.taskByKey("probe", "c"); got.State != tasks.TaskCanceled {
		t.Errorf("sibling c = %+v, want canceled", got)
	}

	// The running sibling is interrupted: it ends canceled, and the job stays failed.
	if err := f.store.CancelTask(f.ctx, b); err != nil {
		t.Fatal(err)
	}
	if f.getJob(j.ID).State != tasks.JobFailed {
		t.Error("job state changed after sibling ended")
	}
}

func TestRequeuePreemptionBumpsOnce(t *testing.T) {
	f := newFixture(t)
	f.job(scan("lib1", tasks.PriorityNormal), probe("a"))
	id := f.pending()["probe/a"].ID

	f.claim(id)
	if err := f.store.Requeue(f.ctx, id, tasks.RequeueOptions{Preempted: true}); err != nil {
		t.Fatal(err)
	}
	got, _ := f.store.GetTask(f.ctx, id)
	if got.State != tasks.TaskPending || got.Priority != tasks.PriorityRequested || !got.Boost || !got.Bumped || got.Attempts != 0 {
		t.Errorf("after first preemption = %+v", got)
	}

	// Priority is capped, and a second preemption does not raise it again.
	f.job(tasks.NewJob{Kind: "metadata", Key: "lib1", Priority: tasks.PriorityBackground}, tasks.NewTask{Kind: "m", Key: "x"})
	mid := f.pending()["m/x"].ID
	f.claim(mid)
	for range 2 {
		if err := f.store.Requeue(f.ctx, mid, tasks.RequeueOptions{Preempted: true}); err != nil {
			t.Fatal(err)
		}
		f.claim(mid)
	}
	if got, _ := f.store.GetTask(f.ctx, mid); got.Priority != tasks.PriorityNormal {
		t.Errorf("priority after two preemptions = %v, want normal (one bump)", got.Priority)
	}

	// Plain requeue (pause, shutdown, unavailable) changes nothing but the state and delay.
	later := f.now.Add(5 * time.Minute)
	if err := f.store.Requeue(f.ctx, mid, tasks.RequeueOptions{RunAfter: later}); err != nil {
		t.Fatal(err)
	}
	got, _ = f.store.GetTask(f.ctx, mid)
	if got.State != tasks.TaskPending || got.Attempts != 0 || !got.RunAfter.Equal(later) {
		t.Errorf("after plain requeue = %+v", got)
	}
	if err := f.store.Requeue(f.ctx, mid, tasks.RequeueOptions{}); !errors.Is(err, tasks.ErrNotRunning) {
		t.Errorf("requeue of pending task: %v", err)
	}
}

func TestRequeueOfCanceledJobCancelsTask(t *testing.T) {
	f := newFixture(t)
	j := f.job(scan("lib1", tasks.PriorityNormal), probe("a"))
	id := f.pending()["probe/a"].ID
	f.claim(id)

	c, err := f.store.CancelJob(f.ctx, j.ID)
	if err != nil || len(c.Running) != 1 || c.Running[0] != id {
		t.Fatalf("cancel = %+v %v", c, err)
	}
	if err := f.store.Requeue(f.ctx, id, tasks.RequeueOptions{}); err != nil {
		t.Fatal(err)
	}
	if got, _ := f.store.GetTask(f.ctx, id); got.State != tasks.TaskCanceled {
		t.Errorf("task = %+v, want canceled", got)
	}
	if _, ok := f.pending()["probe/a"]; ok {
		t.Error("task of a canceled job is pending again")
	}
}

func TestCancelJob(t *testing.T) {
	f := newFixture(t)
	j := f.job(scan("lib1", tasks.PriorityNormal), probe("a"), probe("b"), probe("c"))
	a, b := f.pending()["probe/a"].ID, f.pending()["probe/b"].ID
	f.claim(a)
	if err := f.store.Fail(f.ctx, a, tasks.FailSpec{Err: "x", RetryAt: f.now.Add(time.Hour)}); err != nil {
		t.Fatal(err)
	}
	f.claim(b)

	c, err := f.store.CancelJob(f.ctx, j.ID)
	if err != nil {
		t.Fatal(err)
	}
	if c.Canceled != 1 || len(c.Running) != 1 || c.Running[0] != b {
		t.Errorf("cancellation = %+v", c)
	}
	jj := f.getJob(j.ID)
	if jj.State != tasks.JobCanceled || jj.FinishedAt.IsZero() || jj.TasksTotal != 3 {
		t.Errorf("job = %+v", jj)
	}
	if got, _ := f.store.GetTask(f.ctx, a); got.State != tasks.TaskFailed || !got.RetryAt.IsZero() {
		t.Errorf("failed task = %+v, want failed with its retry cleared", got)
	}
	if _, err := f.store.CancelJob(f.ctx, j.ID); !errors.Is(err, tasks.ErrJobInactive) {
		t.Errorf("second cancel: %v", err)
	}
	if _, err := f.store.RetryFailed(f.ctx, a, tasks.PriorityRequested, false); !errors.Is(err, tasks.ErrJobInactive) {
		t.Errorf("retry in canceled job: %v", err)
	}

	// Canceling a running task of a canceled job leaves the job canceled.
	if err := f.store.CancelTask(f.ctx, b); err != nil {
		t.Fatal(err)
	}
	if f.getJob(j.ID).State != tasks.JobCanceled {
		t.Error("job state changed")
	}
	// The key is free again.
	f.job(scan("lib1", tasks.PriorityNormal))
}

func TestCancelLastPendingTaskCompletesJob(t *testing.T) {
	f := newFixture(t)
	j := f.job(scan("lib1", tasks.PriorityNormal), probe("a"))
	if err := f.store.CancelTask(f.ctx, f.pending()["probe/a"].ID); err != nil {
		t.Fatal(err)
	}
	if jj := f.getJob(j.ID); jj.State != tasks.JobCompleted {
		t.Errorf("job = %+v, want completed", jj)
	}
}

func TestPromoteJobOnlyRaises(t *testing.T) {
	f := newFixture(t)
	j := f.job(scan("lib1", tasks.PriorityBackground), probe("a"), probe("b"))
	b := f.pending()["probe/b"].ID
	f.claim(b)

	changed, err := f.store.PromoteJob(f.ctx, j.ID, tasks.PriorityNormal)
	if err != nil || !changed {
		t.Fatalf("promote = %v %v", changed, err)
	}
	if got := f.getJob(j.ID); got.Priority != tasks.PriorityNormal {
		t.Errorf("job priority = %v", got.Priority)
	}
	if got := f.pending()["probe/a"]; got.Priority != tasks.PriorityNormal {
		t.Errorf("pending task priority = %v", got.Priority)
	}
	if got, _ := f.store.GetTask(f.ctx, b); got.Priority != tasks.PriorityBackground {
		t.Errorf("running task priority = %v, want unchanged", got.Priority)
	}
	if changed, err := f.store.PromoteJob(f.ctx, j.ID, tasks.PriorityBackground); err != nil || changed {
		t.Errorf("lowering = %v %v, want no change", changed, err)
	}
	if got := f.getJob(j.ID); got.Priority != tasks.PriorityNormal {
		t.Errorf("job priority after lowering = %v", got.Priority)
	}
}

func TestPromoteJobConcurrentMaxWins(t *testing.T) {
	// Concurrent promotions of one active job at differing priorities must end
	// with the job and its pending tasks at the highest level anyone asked
	// for, and a promotion that lands after a higher one must not lower it:
	// the test-and-update has to be atomic even when the requests interleave.
	// One promoter per level fires at once; the rotation shifts between runs
	// so the calls reach the store in differing orders. Each run starts from
	// the same low background job.
	levels := []tasks.Priority{tasks.PriorityIdle, tasks.PriorityBackground, tasks.PriorityNormal, tasks.PriorityRequested}
	for _, first := range levels {
		f := newFixture(t)
		j := f.job(scan("lib1", tasks.PriorityBackground), probe("a"), probe("b"), probe("c"))
		f.claim(f.pending()["probe/c"].ID)

		order := []tasks.Priority{first}
		for _, p := range levels {
			if p != first {
				order = append(order, p)
			}
		}
		start := make(chan struct{})
		changed := make([]bool, len(order))
		errs := make([]error, len(order))
		var wg sync.WaitGroup
		for i, p := range order {
			wg.Add(1)
			go func(i int, p tasks.Priority) {
				defer wg.Done()
				<-start
				changed[i], errs[i] = f.store.PromoteJob(f.ctx, j.ID, p)
			}(i, p)
		}
		close(start)
		wg.Wait()
		for i := range order {
			if errs[i] != nil {
				t.Fatalf("promote to %s: %v", order[i], errs[i])
			}
		}

		// Which promoter reports changed depends on the interleaving; the final
		// state does not.
		if got := f.getJob(j.ID); got.Priority != tasks.PriorityRequested {
			t.Errorf("job priority = %s, want requested", got.Priority)
		}
		for key, got := range f.pending() {
			if got.JobID != j.ID || got.Priority != tasks.PriorityRequested {
				t.Errorf("pending %s = %+v, want pending in this job at requested", key, got)
			}
		}
		if running := f.taskByKey("probe", "c"); running.State != tasks.TaskRunning ||
			running.JobID != j.ID || running.Priority != tasks.PriorityBackground {
			t.Errorf("running task after promotion = %+v, want unchanged", running)
		}

		// A late request at the lowest level changes nothing again.
		if changed, err := f.store.PromoteJob(f.ctx, j.ID, tasks.PriorityIdle); err != nil || changed {
			t.Fatalf("low promote = %v %v, want no change", changed, err)
		}
		if got := f.getJob(j.ID); got.Priority != tasks.PriorityRequested {
			t.Errorf("job lowered to %s", got.Priority)
		}
		if got, _ := f.store.GetTask(f.ctx, f.pending()["probe/a"].ID); got.Priority != tasks.PriorityRequested {
			t.Errorf("pending task lowered to %s", got.Priority)
		}
	}
}

func TestPromoteJobAbsentAndInactive(t *testing.T) {
	// Promotions of a job that does not exist or is no longer active fail
	// without touching anything; paused still counts as active.

	t.Run("absent", func(t *testing.T) {
		f := newFixture(t)
		if changed, err := f.store.PromoteJob(f.ctx, "missing", tasks.PriorityRequested); !errors.Is(err, tasks.ErrNotFound) || changed {
			t.Errorf("promote of missing job = %v %v, want ErrNotFound and no change", changed, err)
		}
	})

	for _, tc := range []struct {
		name   string
		finish func(f *fixture, j tasks.Job)
	}{
		{"completed", func(f *fixture, j tasks.Job) {
			f.claim(f.pending()["probe/a"].ID)
			if err := f.store.Succeed(f.ctx, f.taskByKey("probe", "a").ID); err != nil {
				t.Fatal(err)
			}
		}},
		{"failed", func(f *fixture, j tasks.Job) {
			f.claim(f.pending()["probe/a"].ID)
			if _, err := f.store.FailFatal(f.ctx, f.taskByKey("probe", "a").ID, "root missing"); err != nil {
				t.Fatal(err)
			}
		}},
		{"canceled", func(f *fixture, j tasks.Job) {
			if _, err := f.store.CancelJob(f.ctx, j.ID); err != nil {
				t.Fatal(err)
			}
		}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newFixture(t)
			j := f.job(scan("lib1", tasks.PriorityBackground), probe("a"))
			tc.finish(f, j)
			before := f.getJob(j.ID)
			// Snapshot whatever task rows survived finishing: a succeeded task
			// is deleted, a canceled one is not.
			rowState, rowPriority := snapshotTask(t, f, "probe", "a")
			if changed, err := f.store.PromoteJob(f.ctx, j.ID, tasks.PriorityRequested); !errors.Is(err, tasks.ErrJobInactive) || changed {
				t.Fatalf("promote of %s job = %v %v, want ErrJobInactive and no change", before.State, changed, err)
			}
			if after := f.getJob(j.ID); after.State != before.State || after.Priority != before.Priority {
				t.Errorf("job changed from %s/%s to %s/%s", before.State, before.Priority, after.State, after.Priority)
			}
			if gotState, gotPriority := snapshotTask(t, f, "probe", "a"); gotState != rowState || gotPriority != rowPriority {
				t.Errorf("task changed from %s/%s to %s/%s", rowState, rowPriority, gotState, gotPriority)
			}
		})
	}
}

func TestPromoteJobPausedJobIsStillActive(t *testing.T) {
	f := newFixture(t)
	j := f.job(scan("lib1", tasks.PriorityBackground), probe("a"))
	if pj, err := f.store.PauseJob(f.ctx, j.ID); err != nil {
		t.Fatal(err)
	} else if pj.State != tasks.JobPaused {
		t.Fatalf("job = %s, want paused", pj.State)
	}
	if changed, err := f.store.PromoteJob(f.ctx, j.ID, tasks.PriorityRequested); err != nil || !changed {
		t.Fatalf("promote of paused job = %v %v", changed, err)
	}
	if got := f.getJob(j.ID); got.State != tasks.JobPaused || got.Priority != tasks.PriorityRequested {
		t.Errorf("job = %+v, want still paused at requested", got)
	}
	if got := f.pending()["probe/a"]; got.Priority != tasks.PriorityRequested {
		t.Errorf("pending task priority = %s, want requested", got.Priority)
	}
	// Lowering a paused job is still refused.
	if changed, err := f.store.PromoteJob(f.ctx, j.ID, tasks.PriorityNormal); err != nil || changed {
		t.Errorf("lowering of paused job = %v %v, want no change", changed, err)
	}
	if got := f.getJob(j.ID); got.Priority != tasks.PriorityRequested {
		t.Errorf("job priority = %s, want requested", got.Priority)
	}
}

func TestRecover(t *testing.T) {
	f := newFixture(t)
	live := f.job(scan("lib1", tasks.PriorityNormal), probe("a"), probe("b"))
	paused := f.job(scan("lib2", tasks.PriorityNormal), probe("c"))
	pausedFresh := f.job(scan("lib3", tasks.PriorityNormal), probe("d"))
	dead := f.job(scan("lib4", tasks.PriorityNormal), probe("e"))

	a := f.pending()["probe/a"].ID
	f.claim(a)
	c := f.pending()["probe/c"].ID
	f.claim(c)
	if _, err := f.store.PauseJob(f.ctx, paused.ID); err != nil {
		t.Fatal(err)
	}
	if _, err := f.store.PauseJob(f.ctx, pausedFresh.ID); err != nil {
		t.Fatal(err)
	}
	e := f.pending()["probe/e"].ID
	f.claim(e)
	if _, err := f.store.CancelJob(f.ctx, dead.ID); err != nil {
		t.Fatal(err)
	}
	// A retry in flight: attempts survive recovery.
	if err := f.store.Retry(f.ctx, a, "boom", f.now); err != nil {
		t.Fatal(err)
	}
	f.claim(a)

	r, err := f.store.Recover(f.ctx)
	if err != nil {
		t.Fatal(err)
	}
	if r.Requeued != 2 || r.Canceled != 1 || r.Resumed != 2 {
		t.Errorf("recovery = %+v, want 2 requeued, 1 canceled, 2 resumed", r)
	}
	if got, _ := f.store.GetTask(f.ctx, a); got.State != tasks.TaskPending || got.Attempts != 1 || !got.StartedAt.IsZero() {
		t.Errorf("task a = %+v", got)
	}
	if got, _ := f.store.GetTask(f.ctx, e); got.State != tasks.TaskCanceled {
		t.Errorf("task e = %+v, want canceled", got)
	}
	if got := f.getJob(live.ID); got.State != tasks.JobRunning {
		t.Errorf("live job = %v", got.State)
	}
	if got := f.getJob(paused.ID); got.State != tasks.JobRunning {
		t.Errorf("started paused job = %v, want running", got.State)
	}
	if got := f.getJob(pausedFresh.ID); got.State != tasks.JobQueued {
		t.Errorf("unstarted paused job = %v, want queued", got.State)
	}
	if n := len(f.pending()); n != 4 {
		t.Errorf("%d pending tasks, want 4", n)
	}
}

func TestPrune(t *testing.T) {
	f := newFixture(t)
	finish := func(key string) tasks.Job {
		j := f.job(scan(key, tasks.PriorityNormal), probe(key))
		id := f.pending()["probe/"+key].ID
		f.claim(id)
		if err := f.store.Fail(f.ctx, id, tasks.FailSpec{Err: "x"}); err != nil {
			t.Fatal(err)
		}
		if err := f.store.AppendLogs(f.ctx, j.ID, []tasks.LogLine{{Level: "info", Message: key}}, 0); err != nil {
			t.Fatal(err)
		}
		f.advance(time.Hour)
		return f.getJob(j.ID)
	}
	var old, mid []tasks.Job
	for _, k := range []string{"j1", "j2"} {
		old = append(old, finish(k))
	}
	f.advance(48 * time.Hour)
	for _, k := range []string{"j3", "j4", "j5"} {
		mid = append(mid, finish(k))
	}
	active := f.job(scan("live", tasks.PriorityNormal), probe("live"))

	// Keep the newest 3 finished jobs: j1 and j2 go, with their tasks and logs.
	r, err := f.store.Prune(f.ctx, tasks.PrunePolicy{KeepJobs: 3})
	if err != nil {
		t.Fatal(err)
	}
	if r.Jobs != 2 || r.Tasks != 2 || r.Logs != 2 {
		t.Errorf("prune by count = %+v, want 2 jobs, 2 tasks, 2 logs", r)
	}
	for _, j := range old {
		if _, err := f.store.GetJob(f.ctx, j.ID); !errors.Is(err, tasks.ErrNotFound) {
			t.Errorf("job %s survived: %v", j.Key, err)
		}
	}
	for _, j := range mid {
		if _, err := f.store.GetJob(f.ctx, j.ID); err != nil {
			t.Errorf("job %s pruned: %v", j.Key, err)
		}
	}

	// Age: everything finished more than 30 minutes ago, active jobs excepted.
	f.advance(24 * time.Hour)
	r, err = f.store.Prune(f.ctx, tasks.PrunePolicy{MaxAge: 30 * time.Minute})
	if err != nil {
		t.Fatal(err)
	}
	if r.Jobs != 3 || r.Tasks != 3 || r.Logs != 3 {
		t.Errorf("prune by age = %+v, want 3 jobs, 3 tasks, 3 logs", r)
	}
	if _, err := f.store.GetJob(f.ctx, active.ID); err != nil {
		t.Errorf("active job pruned: %v", err)
	}
	if _, ok := f.pending()["probe/live"]; !ok {
		t.Error("active job's task is gone")
	}
}

func TestPruneStandaloneTasksAndOldLogs(t *testing.T) {
	f := newFixture(t)
	if _, err := f.store.EnqueueStandalone(f.ctx, tasks.PriorityRequested, probe("a"), probe("b")); err != nil {
		t.Fatal(err)
	}
	a, b := f.pending()["probe/a"].ID, f.pending()["probe/b"].ID
	f.claim(a)
	if err := f.store.Fail(f.ctx, a, tasks.FailSpec{Err: "x"}); err != nil {
		t.Fatal(err)
	}
	f.claim(b)
	if err := f.store.Fail(f.ctx, b, tasks.FailSpec{Err: "x", RetryAt: f.now.Add(7 * 24 * time.Hour)}); err != nil {
		t.Fatal(err)
	}
	j := f.job(scan("lib1", tasks.PriorityNormal), probe("c"))
	if err := f.store.AppendLogs(f.ctx, j.ID, []tasks.LogLine{{Message: "old"}}, 0); err != nil {
		t.Fatal(err)
	}
	f.advance(2 * time.Hour)
	if err := f.store.AppendLogs(f.ctx, j.ID, []tasks.LogLine{{Message: "new"}}, 0); err != nil {
		t.Fatal(err)
	}

	r, err := f.store.Prune(f.ctx, tasks.PrunePolicy{MaxAge: time.Hour, LogMaxAge: time.Hour})
	if err != nil {
		t.Fatal(err)
	}
	if r.Jobs != 0 || r.Tasks != 1 || r.Logs != 1 {
		t.Errorf("prune = %+v, want 1 task, 1 log", r)
	}
	if _, err := f.store.GetTask(f.ctx, a); !errors.Is(err, tasks.ErrNotFound) {
		t.Errorf("failed standalone task with no retry survived: %v", err)
	}
	if _, err := f.store.GetTask(f.ctx, b); err != nil {
		t.Errorf("failed standalone task with a retry pruned: %v", err)
	}
	lines, err := f.store.JobLogs(f.ctx, j.ID, 0, 0)
	if err != nil || len(lines) != 1 || lines[0].Message != "new" {
		t.Errorf("logs = %+v %v", lines, err)
	}
}

func TestJobLogs(t *testing.T) {
	f := newFixture(t)
	j := f.job(scan("lib1", tasks.PriorityNormal))
	line := func(i int) tasks.LogLine {
		return tasks.LogLine{Level: "info", Message: fmt.Sprint("m", i), Attrs: json.RawMessage(fmt.Sprintf(`{"n":%d}`, i))}
	}
	if err := f.store.AppendLogs(f.ctx, j.ID, []tasks.LogLine{line(1), line(2), line(3)}, 4); err != nil {
		t.Fatal(err)
	}
	if err := f.store.AppendLogs(f.ctx, j.ID, []tasks.LogLine{line(4), line(5), line(6)}, 4); err != nil {
		t.Fatal(err)
	}
	lines, err := f.store.JobLogs(f.ctx, j.ID, 0, 0)
	if err != nil {
		t.Fatal(err)
	}
	if len(lines) != 4 || lines[0].Seq != 3 || lines[3].Seq != 6 || lines[0].Message != "m3" || string(lines[3].Attrs) != `{"n":6}` {
		t.Errorf("logs = %+v, want seq 3..6", lines)
	}
	if after, _ := f.store.JobLogs(f.ctx, j.ID, 4, 1); len(after) != 1 || after[0].Seq != 5 {
		t.Errorf("after 4, limit 1 = %+v", after)
	}
	if err := f.store.AppendLogs(f.ctx, "missing", []tasks.LogLine{line(1)}, 0); err == nil {
		t.Error("log for a missing job was accepted")
	}
}

func TestUpdateJobAndCheckpoint(t *testing.T) {
	f := newFixture(t)
	j := f.job(scan("lib1", tasks.PriorityNormal), probe("a"))
	if err := f.store.UpdateJob(f.ctx, j.ID, tasks.JobData{Progress: json.RawMessage(`{"walked":10}`)}); err != nil {
		t.Fatal(err)
	}
	if err := f.store.UpdateJob(f.ctx, j.ID, tasks.JobData{Result: json.RawMessage(`{"added":3}`), Warnings: json.RawMessage(`["gap"]`)}); err != nil {
		t.Fatal(err)
	}
	got := f.getJob(j.ID)
	if string(got.Progress) != `{"walked":10}` || string(got.Result) != `{"added":3}` || string(got.Warnings) != `["gap"]` {
		t.Errorf("job = %+v", got)
	}
	if err := f.store.UpdateJob(f.ctx, "missing", tasks.JobData{Result: json.RawMessage(`{}`)}); !errors.Is(err, tasks.ErrNotFound) {
		t.Errorf("update of missing job: %v", err)
	}

	id := f.pending()["probe/a"].ID
	if err := f.store.SaveCheckpoint(f.ctx, id, json.RawMessage(`{"dir":"x"}`)); !errors.Is(err, tasks.ErrNotRunning) {
		t.Errorf("checkpoint of pending task: %v", err)
	}
	f.claim(id)
	if err := f.store.SaveCheckpoint(f.ctx, id, json.RawMessage(`{"dir":"x"}`)); err != nil {
		t.Fatal(err)
	}
	if err := f.store.Requeue(f.ctx, id, tasks.RequeueOptions{}); err != nil {
		t.Fatal(err)
	}
	if again := f.claim(id); string(again.Checkpoint) != `{"dir":"x"}` {
		t.Errorf("checkpoint after requeue = %s", again.Checkpoint)
	}
}

func TestPriorityNames(t *testing.T) {
	for _, p := range []tasks.Priority{tasks.PriorityIdle, tasks.PriorityBackground, tasks.PriorityNormal, tasks.PriorityRequested} {
		got, err := tasks.ParsePriority(p.String())
		if err != nil || got != p {
			t.Errorf("round trip of %v = %v %v", p, got, err)
		}
	}
	if _, err := tasks.ParsePriority("urgent"); err == nil {
		t.Error("unknown priority parsed")
	}
}
