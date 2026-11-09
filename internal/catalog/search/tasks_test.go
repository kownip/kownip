package search_test

import (
	"context"
	"encoding/json"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/search"
	"github.com/kownip/moss/internal/platform/tasks"
)

// startScheduler runs a scheduler with the search.reindex kind registered.
func (e *env) startScheduler() (*tasks.Scheduler, *search.Starter) {
	e.t.Helper()
	sched := tasks.New(tasks.Options{Store: tasks.NewStore(e.db), FlushInterval: 10 * time.Millisecond})
	search.Register(sched, e.index)
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() { defer close(done); _ = sched.Run(ctx) }()
	e.t.Cleanup(func() { sched.Close(); cancel(); <-done })
	return sched, search.NewStarter(sched)
}

func (e *env) waitJob(sched *tasks.Scheduler, id string, want tasks.JobState) tasks.Job {
	e.t.Helper()
	deadline := time.Now().Add(10 * time.Second)
	for {
		j, err := sched.Store().GetJob(e.ctx, id)
		if err != nil {
			e.t.Fatal(err)
		}
		if j.State == want {
			return j
		}
		if time.Now().After(deadline) {
			ts, _ := sched.Store().JobTasks(e.ctx, id, tasks.TaskPending, 0)
			for _, tk := range ts {
				e.t.Logf("pending task %s attempts %d error %q", tk.Key, tk.Attempts, tk.LastError)
			}
			e.t.Fatalf("job is %s, want %s", j.State, want)
		}
		time.Sleep(5 * time.Millisecond)
	}
}

func TestReindexJobRebuildsTheIndexAndReportsTheCount(t *testing.T) {
	e := newEnv(t)
	films := e.library("Films", catalog.KindMovies)
	e.movie(films, "Batman", 1989, catalog.MovieUpdate{Overview: "Gotham"})
	// A movie written while the store keeps no index is missing from it, as
	// after a restore of the database from before the index existed.
	e.store.SetIndexer(nil)
	e.movie(films, "Batwing", 1990, catalog.MovieUpdate{})
	e.store.SetIndexer(e.index)
	if before := titles(e.search(search.Query{Text: "bat"})); len(before) != 1 {
		t.Fatalf("the fixture index finds %q, want only the indexed movie", before)
	}

	sched, starter := e.startScheduler()
	job, promoted, err := starter.Start(e.ctx, "user-1")
	if err != nil {
		t.Fatal(err)
	}
	if promoted || job.Kind != search.JobKind || job.Key != search.JobKey || job.Priority != tasks.PriorityRequested || job.CreatedBy != "user-1" {
		t.Errorf("job = %+v promoted %v", job, promoted)
	}
	done := e.waitJob(sched, job.ID, tasks.JobCompleted)

	if got := titles(e.search(search.Query{Text: "bat"})); len(got) != 2 {
		t.Errorf("after the job, search = %q, want both movies", got)
	}
	var res search.Progress
	if err := json.Unmarshal(done.Result, &res); err != nil {
		t.Fatalf("result %s: %v", done.Result, err)
	}
	if res.Total == 0 || res.Done != res.Total {
		t.Errorf("result = %+v, want every entry written", res)
	}
}

func TestReindexStartWhileActiveReturnsTheActiveJobPromoted(t *testing.T) {
	e := newEnv(t)
	sched := tasks.New(tasks.Options{Store: tasks.NewStore(e.db)})
	search.Register(sched, e.index)
	starter := search.NewStarter(sched) // never run: the job stays queued

	first, promoted, err := starter.Start(e.ctx, "")
	if err != nil || promoted {
		t.Fatalf("first start = %v, promoted %v", err, promoted)
	}
	second, promoted, err := starter.Start(e.ctx, "someone")
	if err != nil {
		t.Fatal(err)
	}
	if second.ID != first.ID || !promoted {
		t.Errorf("second start = job %s promoted %v, want the active %s promoted", second.ID, promoted, first.ID)
	}
}

func TestReindexFailureIsRetriedAndLeavesTheOldIndex(t *testing.T) {
	e := newEnv(t)
	films := e.library("Films", catalog.KindMovies)
	e.movie(films, "Batman", 1989, catalog.MovieUpdate{})
	sched, starter := e.startScheduler()
	// The rebuild reads every episode, so a missing table fails it.
	if _, err := e.db.ExecContext(e.ctx, "ALTER TABLE episodes RENAME TO episodes_gone"); err != nil {
		t.Skipf("cannot break the catalog on this driver: %v", err)
	}
	job, _, err := starter.Start(e.ctx, "")
	if err != nil {
		t.Fatal(err)
	}
	deadline := time.Now().Add(10 * time.Second)
	for {
		pending, _ := sched.Store().JobTasks(e.ctx, job.ID, tasks.TaskPending, 0)
		if len(pending) == 1 && pending[0].Attempts == 1 && pending[0].LastError != "" {
			break // failed once, waiting out its backoff
		}
		if time.Now().After(deadline) {
			t.Fatalf("the failed rebuild was not scheduled for a retry: %+v", pending)
		}
		time.Sleep(5 * time.Millisecond)
	}
	if got := titles(e.search(search.Query{Text: "bat"})); len(got) != 1 {
		t.Errorf("the failed rebuild changed the index: %q", got)
	}
}
