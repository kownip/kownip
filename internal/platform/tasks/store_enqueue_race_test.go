package tasks_test

import (
	"errors"
	"fmt"
	"sync"
	"testing"

	"github.com/kownip/moss/internal/platform/db"
	"github.com/kownip/moss/internal/platform/tasks"
)

// These tests race enqueues that touch the same task key. store_concurrency_test.go
// covers InsertJob itself; here the races are between EnqueueStandalone and
// Enqueue (job-owned tasks) and between enqueue and the completion of a job's
// last task. Both go through the store's transaction lock, so what is tested is
// that every interleaving ends in a state the queue's invariants allow, not
// that the calls actually run in parallel inside the database.

// enqueueRounds repeats each key-race with a fresh key. Each round varies which
// priority each caller asks for, so across the suite every level can be the
// first or the last to reach the store.
const enqueueRounds = 8

// completionRounds repeats the enqueue-versus-completion race. The window is
// only one transaction wide, so many attempts are needed for both orders to
// appear; the test asserts the invariants either way and logs how often each
// order happened.
const completionRounds = 16

// enqueueCall is one caller in a key race. A non-empty jobID makes it an
// Enqueue into that job, which uses the job's priority; an empty jobID makes it
// an EnqueueStandalone at prio.
type enqueueCall struct {
	label string
	prio  tasks.Priority
	jobID string
}

type enqueueOutcome struct {
	res tasks.EnqueueResult
	err error
}

// raceEnqueues starts every caller at once and returns one outcome per call.
func raceEnqueues(f *fixture, calls []enqueueCall, key string) []enqueueOutcome {
	outcomes := make([]enqueueOutcome, len(calls))
	start := make(chan struct{})
	var wg sync.WaitGroup
	wg.Add(len(calls))
	for i, c := range calls {
		go func(i int, c enqueueCall) {
			defer wg.Done()
			<-start
			if c.jobID == "" {
				outcomes[i].res, outcomes[i].err = f.store.EnqueueStandalone(f.ctx, c.prio, probe(key))
			} else {
				outcomes[i].res, outcomes[i].err = f.store.Enqueue(f.ctx, c.jobID, probe(key))
			}
		}(i, c)
	}
	close(start)
	wg.Wait()
	return outcomes
}

// countLiveTasksForJob counts the pending and running tasks attached to a job.
func countLiveTasksForJob(t *testing.T, f *fixture, jobID string) int {
	t.Helper()
	var n int
	err := f.db.QueryRow(db.Rebind(f.db,
		"SELECT COUNT(*) FROM tasks WHERE job_id = ? AND state IN ('pending', 'running')"), jobID).Scan(&n)
	if err != nil {
		t.Fatalf("count live tasks of %s: %v", jobID, err)
	}
	return n
}

// countLiveTasksOnFinishedJobs counts live tasks whose job already finished.
// Any value but zero is a leak: a finished job must never own live work.
func countLiveTasksOnFinishedJobs(t *testing.T, f *fixture) int {
	t.Helper()
	var n int
	err := f.db.QueryRow(db.Rebind(f.db,
		"SELECT COUNT(*) FROM tasks t JOIN jobs j ON t.job_id = j.id "+
			"WHERE t.state IN ('pending', 'running') AND j.state NOT IN ('queued', 'running', 'paused')")).Scan(&n)
	if err != nil {
		t.Fatalf("count live tasks on finished jobs: %v", err)
	}
	return n
}

// TestEnqueueStandaloneAndEnqueueConcurrentSameKey races EnqueueStandalone and
// Enqueue calls for one (kind, key) at mixed priorities. Whatever order the
// transactions commit in, the key ends with exactly one live task, raised to
// the highest priority anyone asked for, attached to an active job (or to none)
// whose counters account for it and for nothing else.
func TestEnqueueStandaloneAndEnqueueConcurrentSameKey(t *testing.T) {
	levels := []tasks.Priority{
		tasks.PriorityIdle, tasks.PriorityBackground, tasks.PriorityNormal, tasks.PriorityRequested,
	}
	f := newFixture(t)

	for round := 0; round < enqueueRounds; round++ {
		key := fmt.Sprintf("race-%d", round)
		var (
			calls  []enqueueCall
			jobIDs []string
		)

		// Four jobs, one per level, each owning no seed task, so every task
		// row in this round comes from the race itself.
		for i := 0; i < len(levels); i++ {
			p := levels[(i+round)%len(levels)]
			j := f.job(tasks.NewJob{
				Kind: "scan", Key: fmt.Sprintf("race-job-%d-%d", round, i), Priority: p,
			})
			jobIDs = append(jobIDs, j.ID)
			calls = append(calls, enqueueCall{label: fmt.Sprintf("job-%d", i), prio: p, jobID: j.ID})
		}

		// Eight standalone callers, again spread over all levels. On even
		// rounds the top level is left to the jobs, which forces the task to
		// end up moved into a job; on odd rounds both sides can win it.
		for i := 0; i < 8; i++ {
			p := levels[(i+round)%len(levels)]
			if round%2 == 0 && p == tasks.PriorityRequested {
				p = tasks.PriorityNormal
			}
			calls = append(calls, enqueueCall{label: fmt.Sprintf("standalone-%d", i), prio: p})
		}

		outcomes := raceEnqueues(f, calls, key)

		var added, moved, covered, skipped int
		for i, o := range outcomes {
			if o.err != nil {
				t.Fatalf("round %d, %s: %v", round, calls[i].label, o.err)
			}
			added += o.res.Added
			moved += o.res.Moved
			covered += o.res.Covered
			skipped += o.res.Skipped
			if len(o.res.Pending) != o.res.Added+o.res.Moved {
				t.Errorf("round %d, %s: pending list %d != added %d + moved %d",
					round, calls[i].label, len(o.res.Pending), o.res.Added, o.res.Moved)
			}
		}
		if added != 1 {
			t.Errorf("round %d: %d calls inserted a task, want exactly 1", round, added)
		}
		if moved+covered+added != len(calls) || skipped != 0 {
			t.Errorf("round %d: added %d moved %d covered %d skipped %d, want every one of %d calls to add, move or cover",
				round, added, moved, covered, skipped, len(calls))
		}

		// Exactly one live row for the key, no matter how many callers raced.
		var live int
		if err := f.db.QueryRow(db.Rebind(f.db,
			"SELECT COUNT(*) FROM tasks WHERE kind = 'probe' AND key = ? AND state IN ('pending', 'running')"), key).Scan(&live); err != nil {
			t.Fatalf("round %d: count live tasks: %v", round, err)
		}
		if live != 1 {
			t.Fatalf("round %d: %d live tasks for the key, want 1", round, live)
		}

		got, ok := f.pending()["probe/"+key]
		if !ok {
			t.Fatalf("round %d: the surviving task is not pending", round)
		}
		if got.Priority != tasks.PriorityRequested {
			t.Errorf("round %d: surviving task priority = %s, want requested (the highest asked for)",
				round, got.Priority)
		}

		// The owner, when there is one, is an active racing job whose counters
		// hold exactly this task. Every other racing job must have counted and
		// then released it, so its total is back to zero.
		ownerID := got.JobID
		ownerFound := false
		for _, id := range jobIDs {
			job := f.getJob(id)
			if id == ownerID {
				ownerFound = true
				if !job.State.Active() {
					t.Errorf("round %d: owning job %s is %s, want active", round, id, job.State)
				}
				if job.TasksTotal != 1 || job.TasksDone != 0 || job.TasksFailed != 0 {
					t.Errorf("round %d: owning job counters total %d done %d failed %d, want 1/0/0",
						round, job.TasksTotal, job.TasksDone, job.TasksFailed)
				}
				if job.Priority > got.Priority {
					t.Errorf("round %d: owning job priority %s exceeds its task's %s",
						round, job.Priority, got.Priority)
				}
				continue
			}
			if job.TasksTotal != 0 {
				t.Errorf("round %d: non-owning job %s (priority %s) still counts %d tasks",
					round, id, job.Priority, job.TasksTotal)
			}
		}
		if ownerID != "" && !ownerFound {
			t.Errorf("round %d: surviving task belongs to job %q, which did not race for it", round, ownerID)
		}
		if ownerID == "" {
			// A standalone winner is allowed only when no job ever held it at
			// a higher level; every job's total is checked above.
			t.Logf("round %d: the surviving task stayed standalone", round)
		}
	}
}

// TestEnqueueConcurrentWithLastTaskCompletion races an enqueue against the
// completion of a job's last running task. Whichever transaction wins, a
// completed job must own no live task: either the enqueue lands first and the
// job stays active with the added task counted, or the job completes first and
// the enqueue reports ErrJobInactive without inserting anything.
func TestEnqueueConcurrentWithLastTaskCompletion(t *testing.T) {
	for _, extra := range []int{1, 2} {
		t.Run(fmt.Sprintf("enqueues-%d", extra), func(t *testing.T) {
			f := newFixture(t)
			var enqueueWon, completionWon int

			for round := 0; round < completionRounds; round++ {
				taskKey := fmt.Sprintf("last-%d-%d", extra, round)
				j := f.job(scan(fmt.Sprintf("race-lib-%d-%d", extra, round), tasks.PriorityNormal), probe(taskKey))
				seed := f.pending()["probe/"+taskKey]
				f.claim(seed.ID)

				type enqResult struct {
					res tasks.EnqueueResult
					err error
					key string
				}
				enq := make([]enqResult, extra)
				start := make(chan struct{})
				var wg sync.WaitGroup
				wg.Add(extra + 1)
				var succeedErr error
				succeed := func() {
					defer wg.Done()
					<-start
					succeedErr = f.store.Succeed(f.ctx, seed.ID)
				}
				// Goroutine launch order biases which caller reaches the store
				// first when they are released together, so alternate it: half
				// the rounds start the completion, half the enqueues.
				if round%2 == 0 {
					go succeed()
				}
				for i := 0; i < extra; i++ {
					// Distinct keys, so each enqueue either wins or loses on
					// the job's state alone; no two enqueues dedup each other.
					key := fmt.Sprintf("%s-extra-%d", taskKey, i)
					enq[i].key = key
					go func(i int, key string) {
						defer wg.Done()
						<-start
						enq[i].res, enq[i].err = f.store.Enqueue(f.ctx, j.ID, probe(key))
					}(i, key)
				}
				if round%2 != 0 {
					go succeed()
				}
				close(start)
				wg.Wait()

				if succeedErr != nil {
					t.Fatalf("round %d: succeed: %v", round, succeedErr)
				}
				won := 0
				for i := range enq {
					switch {
					case enq[i].err == nil:
						won++
						if enq[i].res.Added != 1 {
							t.Errorf("round %d enqueue %d: result %+v, want one added task",
								round, i, enq[i].res)
						}
					case errors.Is(enq[i].err, tasks.ErrJobInactive):
						if enq[i].res.Added != 0 || len(enq[i].res.Pending) != 0 {
							t.Errorf("round %d enqueue %d: losing call changed tasks: %+v",
								round, i, enq[i].res)
						}
					default:
						t.Fatalf("round %d enqueue %d: %v, want nil or ErrJobInactive", round, i, enq[i].err)
					}
				}

				job := f.getJob(j.ID)
				live := countLiveTasksForJob(t, f, j.ID)
				if live != won {
					t.Errorf("round %d: %d live tasks attached to the job, want %d", round, live, won)
				}
				if job.TasksTotal != 1+won || job.TasksDone != 1 {
					t.Errorf("round %d: job counters total %d done %d, want %d and 1",
						round, job.TasksTotal, job.TasksDone, 1+won)
				}
				if won > 0 {
					enqueueWon++
					if !job.State.Active() {
						t.Errorf("round %d: job is %s after an enqueue won, want active", round, job.State)
					}
					if !job.FinishedAt.IsZero() {
						t.Errorf("round %d: active job has a finish time", round)
					}
					for i := range enq {
						if enq[i].err != nil {
							continue
						}
						got, ok := f.pending()["probe/"+enq[i].key]
						if !ok || got.JobID != j.ID {
							t.Errorf("round %d: winning task %s = %+v (present %v), want pending in job %s",
								round, enq[i].key, got, ok, j.ID)
						}
					}
					continue
				}

				completionWon++
				if job.State != tasks.JobCompleted {
					t.Errorf("round %d: job is %s after completion won, want completed", round, job.State)
				}
				if job.FinishedAt.IsZero() {
					t.Errorf("round %d: completed job has no finish time", round)
				}
				for i := range enq {
					if _, ok := f.pending()["probe/"+enq[i].key]; ok {
						t.Errorf("round %d: task %s is still live in a completed job", round, enq[i].key)
					}
				}
			}

			t.Logf("enqueue won %d of %d rounds, completion won %d", enqueueWon, completionRounds, completionWon)
			if leaked := countLiveTasksOnFinishedJobs(t, f); leaked != 0 {
				t.Errorf("%d live tasks are attached to finished jobs", leaked)
			}
		})
	}
}
