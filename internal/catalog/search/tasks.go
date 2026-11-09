package search

import (
	"context"
	"encoding/json"
	"sync/atomic"
	"time"

	"github.com/kownip/moss/internal/platform/tasks"
)

const (
	// JobKind is the scheduler job kind of an index rebuild; JobKey its only key.
	JobKind = "reindex"
	JobKey  = "search"
	// KindReindex is the one task of a rebuild job.
	KindReindex = "search.reindex"

	// reindexNoProgress is provisional (docs/task-scheduler.md, Q16): task 16.9
	// measures real rebuilds and proposes a value.
	reindexNoProgress = 30 * time.Minute

	// reportEvery is how often a running rebuild passes its progress on.
	reportEvery = 250 * time.Millisecond
)

// Progress is the progress of a rebuild job: index entries written of total.
type Progress struct {
	Done  int `json:"done"`
	Total int `json:"total"`
}

// Register adds the search.reindex kind to s. It holds no lane beyond the
// workers lane, and a rebuild is preemptible: an interrupted one starts over,
// since it runs in one transaction and has no partial state to resume from.
// Call it before s.Run.
func Register(s *tasks.Scheduler, x *Index) {
	s.Register(tasks.Kind{
		Name:        KindReindex,
		Preemptible: true,
		NoProgress:  reindexNoProgress,
		Handle: func(ctx context.Context, _ tasks.Task, rt tasks.Runtime) error {
			// The rebuild holds a write transaction until it commits, and a
			// progress flush needs the database too. Reporting from the batch
			// callback would make the rebuild wait for that flush, so a
			// separate goroutine reports what the callback last stored.
			var latest atomic.Pointer[Progress]
			stopped := make(chan struct{})
			reported := make(chan struct{})
			go func() {
				defer close(reported)
				tick := time.NewTicker(reportEvery)
				defer tick.Stop()
				var sent *Progress
				for {
					select {
					case <-stopped:
						return
					case <-tick.C:
						if p := latest.Load(); p != sent {
							rt.Report(*p)
							sent = p
						}
					}
				}
			}()
			err := x.Rebuild(ctx, func(done, total int) { latest.Store(&Progress{Done: done, Total: total}) })
			close(stopped)
			<-reported
			if err != nil {
				return err
			}
			last := Progress{}
			if p := latest.Load(); p != nil {
				last = *p
			}
			rt.Report(last)
			rt.SetResult(func(json.RawMessage) any { return last })
			return nil
		},
	})
}

// Starter starts index rebuilds as scheduler jobs.
type Starter struct{ sched *tasks.Scheduler }

func NewStarter(sched *tasks.Scheduler) *Starter { return &Starter{sched: sched} }

// Start is what the admin button calls: a rebuild at the requested level. A
// rebuild already queued, running or paused is promoted to requested and
// returned, and promoted is true. createdBy is the user id.
func (st *Starter) Start(ctx context.Context, createdBy string) (job tasks.Job, promoted bool, err error) {
	return st.sched.StartJob(ctx,
		tasks.NewJob{Kind: JobKind, Key: JobKey, Priority: tasks.PriorityRequested, CreatedBy: createdBy},
		tasks.NewTask{Kind: KindReindex, Key: JobKey})
}
