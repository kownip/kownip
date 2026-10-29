package server

import (
	"context"
	"fmt"
	"log/slog"
	"net/http"
	"sort"
	"time"

	"github.com/kownip/moss/internal/mock/fixtures"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/jobs"
)

// Outcome selects how a scripted job ends. The zero value is a healthy run.
type Outcome string

const (
	OutcomeOK        Outcome = "ok"
	OutcomePartial   Outcome = "partial"
	OutcomeAllFailed Outcome = "all_failed"
)

// Script describes a fake job. The zero value runs a healthy job of the
// kind's default duration.
type Script struct {
	// Outcome is ok, partial or all_failed. Partial fails about half the
	// items, all_failed fails every one.
	Outcome Outcome
	// Duration is the baseline wall time at speed 1 for a 50-item library.
	// Zero keeps the kind's default.
	Duration time.Duration
	// FailEvery, when positive, fails every Nth item and overrides Outcome's
	// failure count.
	FailEvery int
}

const (
	// scanBaseDuration is how long a healthy 50-item scan takes at speed 1,
	// close to a small real library.
	scanBaseDuration     = 10 * time.Minute
	metadataBaseDuration = 5 * time.Minute
	// baseItems is the library size those baselines describe; bigger
	// libraries take proportionally longer.
	baseItems = 50
	// scanSteps is how many progress updates one scan phase reports.
	scanSteps = 20
	// maxFailed caps a scan result's failure list like the real scan does.
	maxFailed = 100
	// maxErrors caps a metadata result's error list like the real refresh does.
	maxErrors = 100
)

// SetJobScript replaces the script for a job kind ("scan" or "metadata").
// Jobs read it when they start, so later changes affect later jobs.
func (s *Server) SetJobScript(kind string, script Script) {
	s.jobMu.Lock()
	defer s.jobMu.Unlock()
	if s.scripts == nil {
		s.scripts = map[string]Script{}
	}
	s.scripts[kind] = script
}

// SetSpeed replaces the duration multiplier. Jobs read it when they start.
func (s *Server) SetSpeed(speed float64) {
	if speed <= 0 {
		speed = 1
	}
	s.jobMu.Lock()
	s.speed = speed
	s.jobMu.Unlock()
}

// Speed returns the current duration multiplier.
func (s *Server) Speed() float64 {
	s.jobMu.RLock()
	defer s.jobMu.RUnlock()
	return s.speed
}

// SetJobLogEntries caps the log ring of each job, like
// MOSS_JOB_LOG_ENTRIES. It must be called before the first job starts.
func (s *Server) SetJobLogEntries(n int) { s.runner.MaxLogEntries = n }

func (s *Server) script(kind string) Script {
	s.jobMu.RLock()
	defer s.jobMu.RUnlock()
	return s.scripts[kind]
}

// scaledDuration scales base by the library size and the speed multiplier.
func (s *Server) scaledDuration(base time.Duration, items int) time.Duration {
	if items < 1 {
		items = 1
	}
	speed := s.Speed()
	if speed <= 0 {
		speed = 1
	}
	d := time.Duration(float64(base) * float64(items) / baseItems / speed)
	if d < 0 {
		return 0
	}
	return d
}

// jobSnapshot converts a runner job to the wire shape the fixtures use, so
// seeded history and live jobs share one JSON shape.
func jobSnapshot(j jobs.Job) fixtures.Job {
	out := fixtures.Job{
		ID:        j.ID,
		Kind:      j.Kind,
		Key:       j.Key,
		State:     string(j.State),
		CreatedAt: j.CreatedAt,
		Progress:  j.Progress,
		Result:    j.Result,
		Error:     j.Error,
	}
	if !j.StartedAt.IsZero() {
		started := j.StartedAt
		out.StartedAt = &started
	}
	if !j.FinishedAt.IsZero() {
		finished := j.FinishedAt
		out.FinishedAt = &finished
	}
	return out
}

// allJobs merges live runner jobs with the seeded completed history, newest
// first. history is replaced on a scenario switch, so it is read under jobMu.
func (s *Server) allJobs() []fixtures.Job {
	s.jobMu.RLock()
	since := s.stateSince
	s.jobMu.RUnlock()
	return s.allJobsSince(since)
}

// allJobsSince is allJobs for a caller that already holds mu.
func (s *Server) allJobsSince(since time.Time) []fixtures.Job {
	live := s.runner.List()
	s.jobMu.RLock()
	history := append([]fixtures.Job(nil), s.history...)
	s.jobMu.RUnlock()
	out := make([]fixtures.Job, 0, len(live)+len(history))
	for _, j := range live {
		if j.CreatedAt.Before(since) {
			continue // a job left over from the scenario before a switch
		}
		out = append(out, jobSnapshot(j))
	}
	out = append(out, history...)
	sort.SliceStable(out, func(i, j int) bool { return out[i].CreatedAt.After(out[j].CreatedAt) })
	return out
}

// jobVisible reports whether a live job belongs to the current scenario.
func (s *Server) jobVisible(created time.Time) bool {
	s.jobMu.RLock()
	defer s.jobMu.RUnlock()
	return !created.Before(s.stateSince)
}

// latestJobFor returns the newest job of a kind for a library, live or seeded.
func (s *Server) latestJobFor(kind, libraryID string) (fixtures.Job, bool) {
	if job, ok := s.runner.Latest(kind, libraryID); ok && s.jobVisible(job.CreatedAt) {
		return jobSnapshot(job), true
	}
	s.jobMu.RLock()
	defer s.jobMu.RUnlock()
	for _, job := range s.history {
		if job.Kind == kind && job.Key == libraryID {
			return job, true
		}
	}
	return fixtures.Job{}, false
}

// historyJob returns a seeded completed job by id.
func (s *Server) historyJob(id string) (fixtures.Job, bool) {
	s.jobMu.RLock()
	defer s.jobMu.RUnlock()
	for _, job := range s.history {
		if job.ID == id {
			return job, true
		}
	}
	return fixtures.Job{}, false
}

// activeJob returns the live job of a kind and library if one blocks another,
// or nil. A seeded history job is finished and never blocks.
func (s *Server) activeJob(kind, libraryID string) *fixtures.Job {
	job, ok := s.runner.Latest(kind, libraryID)
	if !ok || !isActive(string(job.State)) {
		return nil
	}
	snapshot := jobSnapshot(job)
	return &snapshot
}

func isActive(state string) bool {
	return state == fixtures.StateQueued || state == fixtures.StateRunning || state == fixtures.StatePaused
}

// --- listing and lookup ------------------------------------------------

func (s *Server) listJobs(w http.ResponseWriter, _ *http.Request) error {
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": nonNil(s.allJobs())})
	return nil
}

func (s *Server) getJob(w http.ResponseWriter, r *http.Request) error {
	id := r.PathValue("id")
	if job, ok := s.runner.Get(id); ok {
		if !s.jobVisible(job.CreatedAt) {
			return api.NotFound("job not found")
		}
		api.WriteJSON(w, http.StatusOK, jobSnapshot(job))
		return nil
	}
	if job, ok := s.historyJob(id); ok {
		api.WriteJSON(w, http.StatusOK, job)
		return nil
	}
	return api.NotFound("job not found")
}

// jobControl wraps the runner's control routes so a seeded completed job id
// answers like the real server does for a finished job: 409, not 404.
func (s *Server) jobControl(action string, next http.Handler) http.Handler {
	return api.Handle(func(w http.ResponseWriter, r *http.Request) error {
		job, ok := s.historyJob(r.PathValue("id"))
		if !ok {
			next.ServeHTTP(w, r)
			return nil
		}
		if action == "resume" {
			return api.Conflict("not_paused", "job is %s, not paused", job.State).WithDetails(job)
		}
		return api.Conflict("not_running", "job is already %s", job.State).WithDetails(job)
	}, s.log)
}

// --- wire shapes -------------------------------------------------------
//
// These mirror the ScanProgress, ScanResult, MetadataProgress and
// MetadataResult schemas of api/openapi.yaml and the real feature code.

type scanProgress struct {
	Phase      string `json:"phase"`
	Found      int    `json:"found"`
	ToProbe    int    `json:"to_probe"`
	Probed     int    `json:"probed"`
	PhaseDone  int    `json:"phase_done,omitempty"`
	PhaseTotal int    `json:"phase_total,omitempty"`
}

type scanFileError struct {
	Path    string `json:"path"`
	Message string `json:"message"`
}

type scanResult struct {
	Found     int `json:"found"`
	Added     int `json:"added"`
	Updated   int `json:"updated"`
	Unchanged int `json:"unchanged"`
	Restored  int `json:"restored"`
	Removed   int `json:"removed"`
	Purged    int `json:"purged"`
	// Outcome is the script's outcome: ok, partial or all_failed.
	Outcome     Outcome         `json:"outcome"`
	Failed      []scanFileError `json:"failed"`
	FailedTotal int             `json:"failed_total"`
}

type metadataProgress struct {
	Done  int `json:"done"`
	Total int `json:"total"`
}

type metadataResult struct {
	Matched   int      `json:"matched"`
	Unmatched int      `json:"unmatched"`
	Skipped   int      `json:"skipped"`
	Failed    int      `json:"failed"`
	Errors    []string `json:"errors"`
	// ErrorsTotal counts every error, including those beyond the cap in Errors.
	ErrorsTotal int `json:"errors_total"`
}

// --- fake job functions ------------------------------------------------

// newScanJob builds the fake scan for a library of items files.
func (s *Server) newScanJob(lib fixtures.Library, items int, script Script) jobs.Func {
	return func(ctx context.Context, report func(any)) (any, error) {
		log := jobLogger(ctx)
		total := max(items, 1)
		duration := s.scaledDuration(scanBaseDuration, total)
		if script.Duration > 0 {
			duration = s.scaledDuration(script.Duration, total)
		}
		outcome := outcomeOf(script)
		failures := scanFailureCount(script, total)
		res := scanResult{
			Found:       total,
			Added:       total,
			Outcome:     outcome,
			Failed:      make([]scanFileError, 0, min(failures, maxFailed)),
			FailedTotal: failures,
		}
		for i := 0; i < min(failures, maxFailed); i++ {
			res.Failed = append(res.Failed, scanFileError{
				Path:    fmt.Sprintf("%s/file-%04d.mkv", lib.Name, i),
				Message: "probe failed: unsupported codec",
			})
		}
		fails := func(i int) bool { return i < failures }

		report(scanProgress{Phase: "walking"})
		if !phaseProgress(ctx, total, duration*20/100, nil, func(done int) {
			report(scanProgress{Phase: "walking", Found: done, PhaseDone: done})
		}) {
			return res, ctx.Err()
		}

		report(scanProgress{Phase: "indexing", Found: total, PhaseTotal: total})
		if !phaseProgress(ctx, total, duration*30/100, func(i int) {
			if jobs.Sample(i) {
				log.Info("scan: file added", "path", fmt.Sprintf("%s/file-%04d.mkv", lib.Name, i))
			}
		}, func(done int) {
			report(scanProgress{Phase: "indexing", Found: total, PhaseDone: done, PhaseTotal: total})
		}) {
			return res, ctx.Err()
		}

		report(scanProgress{Phase: "probing", Found: total, ToProbe: total, PhaseTotal: total})
		if !phaseProgress(ctx, total, duration*30/100, func(i int) {
			if fails(i) && jobs.Sample(i) {
				log.Warn("scan: probe failed",
					"path", fmt.Sprintf("%s/file-%04d.mkv", lib.Name, i),
					"error", "unsupported codec")
			}
		}, func(done int) {
			report(scanProgress{
				Phase: "probing", Found: total, ToProbe: total, Probed: done,
				PhaseDone: done, PhaseTotal: total,
			})
		}) {
			return res, ctx.Err()
		}

		report(scanProgress{
			Phase: "cleaning", Found: total, ToProbe: total, Probed: total,
			PhaseTotal: total,
		})
		if !phaseProgress(ctx, total, duration*20/100, nil, func(done int) {
			report(scanProgress{
				Phase: "cleaning", Found: total, ToProbe: total, Probed: total,
				PhaseDone: done, PhaseTotal: total,
			})
		}) {
			return res, ctx.Err()
		}

		log.Info("scan: finished",
			"found", res.Found, "added", res.Added, "updated", res.Updated,
			"unchanged", res.Unchanged, "restored", res.Restored,
			"removed", res.Removed, "purged", res.Purged, "failed", res.FailedTotal)
		return res, nil
	}
}

// newMetadataJob builds the fake metadata refresh for a library of items
// movies or series.
func (s *Server) newMetadataJob(lib fixtures.Library, items int, script Script) jobs.Func {
	return func(ctx context.Context, report func(any)) (any, error) {
		log := jobLogger(ctx)
		total := max(items, 1)
		duration := s.scaledDuration(metadataBaseDuration, total)
		if script.Duration > 0 {
			duration = s.scaledDuration(script.Duration, total)
		}
		failures := metadataFailureCount(script, total)
		res := metadataResult{
			Matched:     total - failures,
			Failed:      failures,
			Errors:      make([]string, 0, min(failures, maxErrors)),
			ErrorsTotal: failures,
		}
		for i := 0; i < min(failures, maxErrors); i++ {
			res.Errors = append(res.Errors, fmt.Sprintf("%s (%04d): provider error", lib.Name, i))
		}
		report(metadataProgress{Total: total})
		if !phaseProgress(ctx, total, duration, func(i int) {
			if !jobs.Sample(i) {
				return
			}
			if i < failures {
				log.Warn("metadata: refresh failed",
					"title", fmt.Sprintf("%s %04d", lib.Name, i),
					"id", fmt.Sprintf("%s-%04d", lib.ID, i),
					"error", "provider error")
				return
			}
			log.Info("metadata: matched",
				"title", fmt.Sprintf("%s %04d", lib.Name, i),
				"id", fmt.Sprintf("%s-%04d", lib.ID, i))
		}, func(done int) {
			report(metadataProgress{Done: done, Total: total})
		}) {
			return res, ctx.Err()
		}
		log.Info("metadata: finished",
			"matched", res.Matched, "unmatched", res.Unmatched,
			"skipped", res.Skipped, "failed", res.Failed)
		return res, nil
	}
}

func jobLogger(ctx context.Context) *slog.Logger {
	if log := jobs.Logger(ctx); log != nil {
		return log
	}
	return slog.New(slog.DiscardHandler)
}

func outcomeOf(script Script) Outcome {
	switch script.Outcome {
	case OutcomePartial, OutcomeAllFailed:
		return script.Outcome
	default:
		return OutcomeOK
	}
}

func scanFailureCount(script Script, total int) int {
	if script.FailEvery > 0 {
		return total / script.FailEvery
	}
	switch outcomeOf(script) {
	case OutcomePartial:
		return max(total/2, 1)
	case OutcomeAllFailed:
		return total
	default:
		return 0
	}
}

func metadataFailureCount(script Script, total int) int {
	if script.FailEvery > 0 {
		return total / script.FailEvery
	}
	switch outcomeOf(script) {
	case OutcomePartial:
		return max(total/2, 1)
	case OutcomeAllFailed:
		return total
	default:
		return 0
	}
}

// phaseProgress walks total items, sleeping duration in scanSteps chunks so a
// job takes its scripted time while staying responsive to pause and cancel.
// onItem sees every item, onStep the reported progress. It returns false when
// ctx ended mid-phase.
func phaseProgress(ctx context.Context, total int, duration time.Duration, onItem func(i int), onStep func(done int)) bool {
	if total < 1 {
		total = 1
	}
	steps := min(scanSteps, total)
	chunk := max(total/steps, 1)
	pause := duration / time.Duration(steps)
	for i := 0; i < total; i++ {
		if onItem != nil {
			onItem(i)
		}
		last := i == total-1
		if (i+1)%chunk != 0 && !last {
			continue
		}
		if onStep != nil {
			onStep(i + 1)
		}
		if !sleepCtx(ctx, pause) {
			return false
		}
	}
	return true
}

// sleepCtx waits d or until ctx ends.
func sleepCtx(ctx context.Context, d time.Duration) bool {
	if d <= 0 {
		return ctx.Err() == nil
	}
	timer := time.NewTimer(d)
	defer timer.Stop()
	select {
	case <-ctx.Done():
		return false
	case <-timer.C:
		return true
	}
}
