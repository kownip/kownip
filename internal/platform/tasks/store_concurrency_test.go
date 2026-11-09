package tasks_test

import (
	"errors"
	"fmt"
	"sync"
	"testing"

	"github.com/kownip/moss/internal/platform/tasks"
)

// concurrentInserts is the number of callers racing in each test. It is high
// enough to make every caller line up on the uniqueness constraint without
// making the suite slow.
const concurrentInserts = 16

type insertOutcome struct {
	job tasks.Job
	res tasks.EnqueueResult
	err error
}

// raceInsert calls the store from n goroutines that all start together, so
// their transactions overlap as much as the driver allows, and returns one
// outcome per caller in call order.
func raceInsert(t *testing.T, n int, call func(i int) insertOutcome) []insertOutcome {
	t.Helper()
	outcomes := make([]insertOutcome, n)
	start := make(chan struct{})
	var wg sync.WaitGroup
	wg.Add(n)
	for i := 0; i < n; i++ {
		go func(i int) {
			defer wg.Done()
			<-start
			outcomes[i] = call(i)
		}(i)
	}
	close(start)
	wg.Wait()
	return outcomes
}

// TestInsertJobConcurrentSameKeyOneWinner is the enqueue race: many callers
// ask for the same (kind, key) at once. Exactly one wins; every other call
// must see ErrJobActive carrying the winner's job, not a raw unique-constraint
// error, and must leave no tasks behind.
func TestInsertJobConcurrentSameKeyOneWinner(t *testing.T) {
	f := newFixture(t)
	nj := tasks.NewJob{Kind: "scan", Key: "lib1", Priority: tasks.PriorityNormal}

	outcomes := raceInsert(t, concurrentInserts, func(i int) insertOutcome {
		job, res, err := f.store.InsertJob(f.ctx, nj, probe(fmt.Sprintf("seed-%d", i)))
		return insertOutcome{job: job, res: res, err: err}
	})

	winnerIdx := -1
	for i, o := range outcomes {
		if o.err != nil {
			continue
		}
		if winnerIdx >= 0 {
			t.Errorf("calls %d and %d both inserted a job", winnerIdx, i)
			continue
		}
		winnerIdx = i
	}
	if winnerIdx < 0 {
		t.Fatalf("none of %d concurrent inserts succeeded", concurrentInserts)
	}
	winner := outcomes[winnerIdx]
	if winner.job.ID == "" {
		t.Fatal("winning insert returned an empty job ID")
	}
	if winner.job.State != tasks.JobQueued {
		t.Errorf("winner job state = %v, want queued", winner.job.State)
	}
	if winner.res.Added != 1 || len(winner.res.Pending) != 1 {
		t.Errorf("winner result = %+v, want its one seed task added", winner.res)
	}

	for i, o := range outcomes {
		if i == winnerIdx {
			continue
		}
		if !errors.Is(o.err, tasks.ErrJobActive) {
			t.Errorf("call %d: err = %v, want ErrJobActive; a raw uniqueness error must not escape", i, o.err)
			continue
		}
		if o.job.ID != winner.job.ID {
			t.Errorf("call %d: returned job %q, want the active job %q", i, o.job.ID, winner.job.ID)
		}
		if o.job.Kind != nj.Kind || o.job.Key != nj.Key || o.job.State != tasks.JobQueued {
			t.Errorf("call %d: returned job = %+v, want the queued %s/%s job", i, o.job, nj.Kind, nj.Key)
		}
		if o.res.Added != 0 || o.res.Moved != 0 || o.res.Covered != 0 || o.res.Skipped != 0 || len(o.res.Pending) != 0 {
			t.Errorf("call %d: losing insert changed tasks: %+v", i, o.res)
		}
	}

	// The database holds one job and only the winner's seed task.
	jobs, err := f.store.ListJobs(f.ctx)
	if err != nil {
		t.Fatal(err)
	}
	if len(jobs) != 1 || jobs[0].ID != winner.job.ID {
		t.Fatalf("stored jobs = %+v, want only the winner %q", jobs, winner.job.ID)
	}
	active, ok, err := f.store.ActiveJob(f.ctx, nj.Kind, nj.Key)
	if err != nil || !ok || active.ID != winner.job.ID {
		t.Errorf("ActiveJob = %q (%v, %v), want the winner %q", active.ID, ok, err, winner.job.ID)
	}
	pending := f.pending()
	wantKey := fmt.Sprintf("probe/seed-%d", winnerIdx)
	if len(pending) != 1 || pending[wantKey].JobID != winner.job.ID {
		t.Errorf("pending tasks = %+v, want only %s in job %q", pending, wantKey, winner.job.ID)
	}
}

// TestInsertJobConcurrentDifferentKeysIndependent checks the other half of the
// contract: the uniqueness key is (kind, key), so callers asking for different
// keys in the same instant must all get their own job and seed task.
func TestInsertJobConcurrentDifferentKeysIndependent(t *testing.T) {
	f := newFixture(t)

	outcomes := raceInsert(t, concurrentInserts, func(i int) insertOutcome {
		nj := tasks.NewJob{Kind: "scan", Key: fmt.Sprintf("lib-%d", i), Priority: tasks.PriorityNormal}
		job, res, err := f.store.InsertJob(f.ctx, nj, probe(fmt.Sprintf("seed-%d", i)))
		return insertOutcome{job: job, res: res, err: err}
	})

	seen := make(map[string]bool, concurrentInserts)
	for i, o := range outcomes {
		if o.err != nil {
			t.Errorf("call %d: err = %v, want a successful independent insert", i, o.err)
			continue
		}
		if o.job.ID == "" {
			t.Errorf("call %d: empty job ID", i)
			continue
		}
		if seen[o.job.ID] {
			t.Errorf("call %d: duplicate job ID %q", i, o.job.ID)
		}
		seen[o.job.ID] = true
		if o.job.Key != fmt.Sprintf("lib-%d", i) || o.job.State != tasks.JobQueued {
			t.Errorf("call %d: job = %+v, want queued job for lib-%d", i, o.job, i)
		}
		if o.res.Added != 1 || len(o.res.Pending) != 1 {
			t.Errorf("call %d: result = %+v, want its one seed task added", i, o.res)
		}
		active, ok, err := f.store.ActiveJob(f.ctx, "scan", fmt.Sprintf("lib-%d", i))
		if err != nil || !ok || active.ID != o.job.ID {
			t.Errorf("call %d: ActiveJob = %q (%v, %v), want %q", i, active.ID, ok, err, o.job.ID)
		}
	}

	if len(seen) != concurrentInserts {
		t.Errorf("%d distinct jobs returned, want %d", len(seen), concurrentInserts)
	}
	jobs, err := f.store.ListJobs(f.ctx)
	if err != nil {
		t.Fatal(err)
	}
	if len(jobs) != concurrentInserts {
		t.Errorf("%d jobs stored, want %d", len(jobs), concurrentInserts)
	}
	pending := f.pending()
	if len(pending) != concurrentInserts {
		t.Errorf("%d pending tasks stored, want %d", len(pending), concurrentInserts)
	}
	for key, p := range pending {
		if !seen[p.JobID] {
			t.Errorf("pending task %s belongs to unknown job %q", key, p.JobID)
		}
	}
}
