package tasks_test

import (
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"sync"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/db"
	"github.com/kownip/moss/internal/platform/tasks"
)

// The store-level checks here focus on the two places where batching and job
// state changes meet: AppendLogs writes a job's log in fixed-size INSERT
// batches with retention applied after the last batch, and Enqueue races a job
// being canceled. Both must leave the database in a state the counters and the
// queue invariants describe.

// logLineAt builds one stored log line with a distinct timestamp, level,
// message and attrs, so a round trip can be checked field by field.
func logLineAt(i int, at time.Time) tasks.LogLine {
	level := "info"
	if i%3 == 0 {
		level = "warn"
	}
	return tasks.LogLine{
		At:      at,
		Level:   level,
		Message: fmt.Sprintf("line-%04d", i),
		Attrs:   json.RawMessage(fmt.Sprintf(`{"i":%d}`, i)),
	}
}

// appendLogLines appends n lines numbered first..first+n-1, one millisecond
// apart, and fails the test if the append is rejected.
func appendLogLines(t *testing.T, f *fixture, jobID string, first, n, keep int) {
	t.Helper()
	lines := make([]tasks.LogLine, n)
	for i := range lines {
		lines[i] = logLineAt(first+i, f.now.Add(time.Duration(first+i)*time.Millisecond))
	}
	if err := f.store.AppendLogs(f.ctx, jobID, lines, keep); err != nil {
		t.Fatalf("append %d lines from %d: %v", n, first, err)
	}
}

// expectLogWindow checks that the stored log is exactly the contiguous seq
// range first..last, with every field of each line intact.
func expectLogWindow(t *testing.T, f *fixture, jobID string, first, last int) {
	t.Helper()
	lines, err := f.store.JobLogs(f.ctx, jobID, 0, 0)
	if err != nil {
		t.Fatalf("read logs: %v", err)
	}
	want := last - first + 1
	if len(lines) != want {
		t.Fatalf("stored %d lines, want %d (seq %d..%d)", len(lines), want, first, last)
	}
	for i, got := range lines {
		n := first + i
		if got.Seq != int64(n) {
			t.Errorf("line %d: seq = %d, want %d", i, got.Seq, n)
		}
		wantLine := logLineAt(int(got.Seq), f.now.Add(time.Duration(got.Seq)*time.Millisecond))
		if got.At.UnixMilli() != wantLine.At.UnixMilli() {
			t.Errorf("seq %d: at = %s, want %s", got.Seq, got.At, wantLine.At)
		}
		if got.Level != wantLine.Level || got.Message != wantLine.Message {
			t.Errorf("seq %d: level/message = %q/%q, want %q/%q",
				got.Seq, got.Level, got.Message, wantLine.Level, wantLine.Message)
		}
		if string(got.Attrs) != string(wantLine.Attrs) {
			t.Errorf("seq %d: attrs = %s, want %s", got.Seq, got.Attrs, wantLine.Attrs)
		}
	}
}

// TestAppendLogsBatchesOverHundredLines writes more than the store's internal
// 100-parameter batch in one call. Every line must keep its sequence, time,
// level, message and attrs, and reads starting mid-log must continue from the
// right sequence.
func TestAppendLogsBatchesOverHundredLines(t *testing.T) {
	f := newFixture(t)
	j := f.job(scan("logs-batch", tasks.PriorityNormal))

	const n = 250 // 100 + 100 + 50: three INSERT batches
	appendLogLines(t, f, j.ID, 1, n, 0)
	expectLogWindow(t, f, j.ID, 1, n)

	// Reading after the first batch boundary continues at seq 101.
	got, err := f.store.JobLogs(f.ctx, j.ID, 100, 100)
	if err != nil {
		t.Fatal(err)
	}
	if len(got) != 100 || got[0].Seq != 101 || got[99].Seq != 200 {
		t.Fatalf("after 100, limit 100: %d lines, first seq %d, last seq %d; want 100 lines 101..200",
			len(got), got[0].Seq, got[len(got)-1].Seq)
	}
	if tail, err := f.store.JobLogs(f.ctx, j.ID, n, 0); err != nil || len(tail) != 0 {
		t.Errorf("after last seq = %d lines, %v; want none", len(tail), err)
	}
}

// TestAppendLogsRetentionAcrossBatchBoundaries appends batches larger than the
// internal INSERT batch while trimming to a keep cap that falls inside the
// first batch, then repeats appends so the cap is applied across call
// boundaries too. The surviving window must stay contiguous and correctly
// sequenced each time.
func TestAppendLogsRetentionAcrossBatchBoundaries(t *testing.T) {
	f := newFixture(t)
	j := f.job(scan("logs-retain", tasks.PriorityNormal))

	// 150 lines in one call, keeping 120: the trim cut (seq 31) falls inside
	// the first 100-line INSERT batch.
	appendLogLines(t, f, j.ID, 1, 150, 120)
	expectLogWindow(t, f, j.ID, 31, 150)

	// A second append continues the sequence and trims again: 111..230.
	appendLogLines(t, f, j.ID, 151, 80, 120)
	expectLogWindow(t, f, j.ID, 111, 230)

	// A third, >100-line append with a larger cap: 181..380.
	appendLogLines(t, f, j.ID, 231, 150, 200)
	expectLogWindow(t, f, j.ID, 181, 380)

	// The next sequence is still one past the highest ever written, even
	// though earlier lines were trimmed away.
	appendLogLines(t, f, j.ID, 381, 1, 200)
	expectLogWindow(t, f, j.ID, 182, 381)
}

// TestAppendLogsRollbackOnInvalidJob appends a multi-batch log to a job that
// does not exist. The whole call must fail and leave no rows behind, and a
// valid job's log and next sequence must be unaffected.
func TestAppendLogsRollbackOnInvalidJob(t *testing.T) {
	f := newFixture(t)
	j := f.job(scan("logs-valid", tasks.PriorityNormal))
	appendLogLines(t, f, j.ID, 1, 3, 0)

	lines := make([]tasks.LogLine, 250)
	for i := range lines {
		lines[i] = logLineAt(i, f.now)
	}
	if err := f.store.AppendLogs(f.ctx, "missing-job", lines, 0); err == nil {
		t.Fatal("append to a missing job was accepted")
	}

	// Nothing was committed for the missing job, even from the first (partial)
	// INSERT batch.
	var leaked int
	if err := f.db.QueryRow(db.Rebind(f.db,
		"SELECT COUNT(*) FROM job_logs WHERE job_id = ?"), "missing-job").Scan(&leaked); err != nil {
		t.Fatalf("count missing job logs: %v", err)
	}
	if leaked != 0 {
		t.Errorf("%d log lines committed for the missing job", leaked)
	}

	// The valid job is untouched and its sequence continues from 4.
	expectLogWindow(t, f, j.ID, 1, 3)
	appendLogLines(t, f, j.ID, 4, 2, 0)
	expectLogWindow(t, f, j.ID, 1, 5)

	// Sequences are per job: another job starts at 1 regardless of the
	// failed append and the first job's progress.
	other := f.job(scan("logs-other", tasks.PriorityNormal))
	appendLogLines(t, f, other.ID, 1, 1, 0)
	expectLogWindow(t, f, other.ID, 1, 1)
}

// TestEnqueueConcurrentWithCancelJob races one Enqueue against CancelJob on
// the same job. Either the enqueue commits first and its task is canceled with
// the seed, or cancel wins and the enqueue reports ErrJobInactive without
// inserting anything. In both orders the canceled job owns no pending or
// running task and its counters match the stored rows.
func TestEnqueueConcurrentWithCancelJob(t *testing.T) {
	const rounds = 16
	f := newFixture(t)
	var enqueueWon, cancelWon int

	for round := 0; round < rounds; round++ {
		seedKey := fmt.Sprintf("cancel-seed-%d", round)
		enqKey := fmt.Sprintf("cancel-extra-%d", round)
		j := f.job(scan(fmt.Sprintf("cancel-job-%d", round), tasks.PriorityNormal), probe(seedKey))

		type cancelResult struct {
			c   tasks.Cancellation
			err error
		}
		var (
			enqRes  tasks.EnqueueResult
			enqErr  error
			cancelR cancelResult
		)

		start := make(chan struct{})
		var wg sync.WaitGroup
		wg.Add(2)
		enqueue := func() {
			defer wg.Done()
			<-start
			enqRes, enqErr = f.store.Enqueue(f.ctx, j.ID, probe(enqKey))
		}
		cancel := func() {
			defer wg.Done()
			<-start
			cancelR.c, cancelR.err = f.store.CancelJob(f.ctx, j.ID)
		}
		// Goroutine launch order biases which transaction reaches the store
		// first; alternate it so both interleavings get a chance.
		if round%2 == 0 {
			go cancel()
			go enqueue()
		} else {
			go enqueue()
			go cancel()
		}
		close(start)
		wg.Wait()

		if cancelR.err != nil {
			t.Fatalf("round %d: cancel: %v", round, cancelR.err)
		}
		if len(cancelR.c.Running) != 0 {
			t.Errorf("round %d: cancel reported running tasks %v, want none", round, cancelR.c.Running)
		}

		won := enqErr == nil
		switch {
		case won:
			enqueueWon++
			if enqRes.Added != 1 || len(enqRes.Pending) != 1 {
				t.Errorf("round %d: enqueue result %+v, want one added task", round, enqRes)
			}
		case errors.Is(enqErr, tasks.ErrJobInactive):
			cancelWon++
			if enqRes.Added != 0 || enqRes.Moved != 0 || enqRes.Covered != 0 ||
				enqRes.Skipped != 0 || len(enqRes.Pending) != 0 {
				t.Errorf("round %d: losing enqueue changed tasks: %+v", round, enqRes)
			}
		default:
			t.Fatalf("round %d: enqueue: %v, want nil or ErrJobInactive", round, enqErr)
		}

		// The job is canceled in either order, with no live work left.
		job := f.getJob(j.ID)
		if job.State != tasks.JobCanceled {
			t.Errorf("round %d: job state = %s, want canceled", round, job.State)
		}
		if job.FinishedAt.IsZero() {
			t.Errorf("round %d: canceled job has no finish time", round)
		}
		if live := countLiveTasksForJob(t, f, j.ID); live != 0 {
			t.Errorf("round %d: %d pending or running tasks left in the canceled job", round, live)
		}
		var pending int
		if err := f.db.QueryRow(db.Rebind(f.db,
			"SELECT COUNT(*) FROM tasks WHERE job_id = ? AND state = 'pending'"), j.ID).Scan(&pending); err != nil {
			t.Fatalf("round %d: count pending: %v", round, err)
		}
		if pending != 0 {
			t.Errorf("round %d: %d pending tasks in the canceled job", round, pending)
		}

		// Counters describe the seed plus the extra task exactly when the
		// enqueue won.
		wantTasks := 1
		if won {
			wantTasks++
		}
		var stored int
		if err := f.db.QueryRow(db.Rebind(f.db,
			"SELECT COUNT(*) FROM tasks WHERE job_id = ?"), j.ID).Scan(&stored); err != nil {
			t.Fatalf("round %d: count stored tasks: %v", round, err)
		}
		if stored != wantTasks {
			t.Errorf("round %d: %d stored tasks, want %d", round, stored, wantTasks)
		}
		if job.TasksTotal != wantTasks || job.TasksDone != 0 || job.TasksFailed != 0 {
			t.Errorf("round %d: job counters total %d done %d failed %d, want %d/0/0",
				round, job.TasksTotal, job.TasksDone, job.TasksFailed, wantTasks)
		}
		if cancelR.c.Canceled != wantTasks {
			t.Errorf("round %d: cancel reported %d canceled tasks, want %d",
				round, cancelR.c.Canceled, wantTasks)
		}

		// The extra task exists only if the enqueue won, and then it is
		// canceled rather than pending.
		var state string
		err := f.db.QueryRow(db.Rebind(f.db,
			"SELECT state FROM tasks WHERE kind = 'probe' AND key = ?"), enqKey).Scan(&state)
		if won {
			if err != nil || state != string(tasks.TaskCanceled) {
				t.Errorf("round %d: winning task state = %q (%v), want canceled", round, state, err)
			}
		} else if !errors.Is(err, sql.ErrNoRows) {
			t.Errorf("round %d: losing enqueue left a task row behind: state %q err %v", round, state, err)
		}
	}

	t.Logf("enqueue won %d of %d rounds, cancel won %d", enqueueWon, rounds, cancelWon)
	if leaked := countLiveTasksOnFinishedJobs(t, f); leaked != 0 {
		t.Errorf("%d live tasks are attached to finished jobs", leaked)
	}
	if pending := f.pending(); len(pending) != 0 {
		t.Errorf("%d tasks are still pending after every job was canceled", len(pending))
	}
}
