package scan

import (
	"context"
	"encoding/json"
	"fmt"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/tasks"
)

const (
	// JobKind tags scan jobs. A scan job's key is the library id.
	JobKind = "scan"
	// KindWalk is the one task per scan that walks the library.
	KindWalk = "scan.walk"
	// KindProbe is one file to probe, in the scan job.
	KindProbe = "probe"
)

// Provisional limits (docs/task-scheduler.md, Q16): task 16.9 measures real
// durations and proposes revised values.
const (
	walkNoProgress = 30 * time.Minute
	probeTimeout   = 5 * time.Minute
)

// Register adds the scan.walk and probe kinds to s. Call it before s.Run.
func Register(s *tasks.Scheduler, sc *Scanner) {
	s.Register(tasks.Kind{
		Name: KindWalk, Handle: sc.walk,
		Lanes:       []string{tasks.LaneDisk},
		Preemptible: true,
		NoProgress:  walkNoProgress,
	})
	s.Register(tasks.Kind{
		Name: KindProbe, Handle: sc.probe,
		Lanes:        []string{tasks.LaneDisk},
		SkipIfFailed: true,
		Timeout:      probeTimeout,
		Backoff:      tasks.Steps(time.Minute, 10*time.Minute),
	})
}

// Starter starts scans as scheduler jobs.
type Starter struct {
	sched *tasks.Scheduler
	store *catalog.Store
}

func NewStarter(sched *tasks.Scheduler, store *catalog.Store) *Starter {
	return &Starter{sched: sched, store: store}
}

// Start is what a person asking for a scan calls (startScan). It starts the
// library's scan job at the requested level; if one is already queued,
// running or paused, that job is promoted to requested instead and returned,
// and promoted is true (Q12). createdBy is the user id, empty when moss starts
// it. The error wraps catalog.ErrNotFound for an unknown library.
func (st *Starter) Start(ctx context.Context, libraryID, createdBy string) (job tasks.Job, promoted bool, err error) {
	return st.start(ctx, libraryID, tasks.PriorityRequested, createdBy)
}

// StartTimed is what the timer calls: a scan at the normal level. If the
// library already has an active scan it does nothing and reports started
// false; the timer never promotes anything.
func (st *Starter) StartTimed(ctx context.Context, libraryID string) (started bool, err error) {
	if _, active, err := st.sched.Store().ActiveJob(ctx, JobKind, libraryID); err != nil || active {
		return false, err
	}
	_, promoted, err := st.start(ctx, libraryID, tasks.PriorityNormal, "")
	return err == nil && !promoted, err
}

func (st *Starter) start(ctx context.Context, libraryID string, p tasks.Priority, createdBy string) (tasks.Job, bool, error) {
	if _, err := st.store.GetLibrary(ctx, libraryID); err != nil {
		return tasks.Job{}, false, fmt.Errorf("scan: %w", err)
	}
	return st.sched.StartJob(ctx,
		tasks.NewJob{Kind: JobKind, Key: libraryID, Priority: p, CreatedBy: createdBy},
		tasks.NewTask{Kind: KindWalk, Key: libraryID})
}

// JobResult reads a scan job's result: the walk's counters, plus the probe
// failures taken from the job's failed tasks (at most maxFailed listed,
// FailedTotal counting them all) and the outcome. A job whose walk has not
// finished has the counters of an empty result.
func JobResult(ctx context.Context, store *tasks.Store, job tasks.Job) (Result, error) {
	var res Result
	if len(job.Result) > 0 {
		if err := json.Unmarshal(job.Result, &res); err != nil {
			return Result{}, fmt.Errorf("scan: job result: %w", err)
		}
	}
	probeFailures := job.TasksFailed
	if probeFailures > 0 {
		failed, err := store.JobTasks(ctx, job.ID, tasks.TaskFailed, maxFailed)
		if err != nil {
			return Result{}, err
		}
		var errs []FileError
		for _, t := range failed {
			if t.Kind != KindProbe {
				continue
			}
			var p probePayload
			_ = json.Unmarshal(t.Payload, &p)
			errs = append(errs, FileError{RelPath: p.Path, Message: t.LastError})
		}
		res.FailedTotal += probeFailures
		room := maxFailed - len(res.Failed)
		if len(errs) > room {
			errs = errs[:max(room, 0)]
		}
		res.Failed = append(res.Failed, errs...)
	}
	// Added and Updated count a file before its probe, so a probe failure still
	// appears in them. Subtract those failures to count files processed
	// without error; walk failures have no matching file counter and do not
	// reduce it. This is the conservative reading of "succeeded".
	succeeded := res.Added + res.Updated + res.Unchanged + res.Restored - probeFailures
	res.Outcome = classifyOutcome(succeeded, res.FailedTotal)
	return res, nil
}

// FailedProbe is a probe task that ended failed, as the admin library page
// lists it.
type FailedProbe struct {
	TaskID   string
	Version  string // the file version the task probed; a changed file gets a new task
	Error    string
	Attempts int
	At       time.Time
}

// maxFailedProbes bounds how many failed probe tasks FailedProbes reads.
const maxFailedProbes = 5000

// FailedProbes returns the stored failed probe tasks by file id, latest failure
// first when a file has more than one (a changed file is probed again under a
// new key). A job's failed tasks are kept until the job is pruned, so this is
// the failure history of the jobs still stored.
func FailedProbes(ctx context.Context, store *tasks.Store) (map[string]FailedProbe, error) {
	failed, err := store.FailedTasks(ctx, KindProbe, maxFailedProbes)
	if err != nil {
		return nil, err
	}
	out := make(map[string]FailedProbe, len(failed))
	for _, t := range failed {
		var p probePayload
		if err := json.Unmarshal(t.Payload, &p); err != nil || p.FileID == "" {
			continue
		}
		if _, seen := out[p.FileID]; seen {
			continue
		}
		out[p.FileID] = FailedProbe{TaskID: t.ID, Version: p.Version, Error: t.LastError, Attempts: t.Attempts, At: t.FinishedAt}
	}
	return out, nil
}
