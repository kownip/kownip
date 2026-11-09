// Package jobsapi serves the admin routes of the task scheduler: the job list
// and controls, the job log (stored, polled or streamed), the queue view and
// its live task log, task detail and retry, the start routes of scans,
// metadata refreshes and index rebuilds, per-title refresh, and a library's
// unprobed and failed files. Every route is admin only; internal/server gates
// them. See docs/task-scheduler.md.
package jobsapi

import (
	"context"
	"encoding/json"
	"errors"
	"log/slog"
	"net/http"
	"strings"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/metadata"
	"github.com/kownip/moss/internal/catalog/scan"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/identity"
	"github.com/kownip/moss/internal/platform/tasks"
)

// ScanStarter starts a scan job for a library at the requested level, or
// promotes the active one.
type ScanStarter interface {
	Start(ctx context.Context, libraryID, createdBy string) (job tasks.Job, promoted bool, err error)
}

// MetadataStarter starts library metadata jobs and per-title refreshes.
type MetadataStarter interface {
	StartLibrary(ctx context.Context, libraryID string, p tasks.Priority, createdBy string) (job tasks.Job, promoted bool, err error)
	RefreshTitle(ctx context.Context, ref metadata.TitleRef) error
}

// ReindexStarter starts a search index rebuild.
type ReindexStarter interface {
	Start(ctx context.Context, createdBy string) (job tasks.Job, promoted bool, err error)
}

// Titles reads the stored provider records a per-title refresh starts from.
type Titles interface {
	GetTitleMetadata(ctx context.Context, id string) (catalog.TitleMetadata, error)
	TitleLinks(ctx context.Context, id string) ([]catalog.TitleLink, error)
}

// Libraries reads what a library's file list needs.
type Libraries interface {
	GetLibrary(ctx context.Context, id string) (catalog.Library, error)
	GetVideoFile(ctx context.Context, id string) (catalog.VideoFile, error)
	UnprobedFiles(ctx context.Context, libraryID, after string, limit int) ([]catalog.VideoFile, int, error)
}

// Handler serves the routes. Routes that need a collaborator are registered
// only when it is set.
type Handler struct {
	sched     *tasks.Scheduler
	scans     ScanStarter
	meta      MetadataStarter
	reindex   ReindexStarter
	titles    Titles
	libraries Libraries
	log       *slog.Logger
}

// New returns a Handler over the scheduler.
func New(sched *tasks.Scheduler, log *slog.Logger) *Handler {
	if log == nil {
		log = slog.New(slog.DiscardHandler)
	}
	return &Handler{sched: sched, log: log}
}

// WithScans serves the scan routes of a library from s.
func (h *Handler) WithScans(s ScanStarter) *Handler { h.scans = s; return h }

// WithMetadata serves the metadata refresh routes from m.
func (h *Handler) WithMetadata(m MetadataStarter) *Handler { h.meta = m; return h }

// WithReindex serves POST /api/v1/admin/search/reindex from r.
func (h *Handler) WithReindex(r ReindexStarter) *Handler { h.reindex = r; return h }

// WithTitles serves POST /api/v1/metadata/{id}/refresh; it needs WithMetadata too.
func (h *Handler) WithTitles(t Titles) *Handler { h.titles = t; return h }

// WithLibraries serves GET /api/v1/libraries/{id}/files.
func (h *Handler) WithLibraries(l Libraries) *Handler { h.libraries = l; return h }

// Routes registers the endpoints.
func (h *Handler) Routes(r api.Router) {
	handle := func(pattern string, f api.HandlerFunc) { r.Handle(pattern, api.Handle(f, h.log)) }
	handle("GET /api/v1/jobs", h.list)
	handle("GET /api/v1/jobs/{id}", h.get)
	handle("GET /api/v1/jobs/{id}/logs", h.logs)
	handle("GET /api/v1/jobs/{id}/tasks", h.jobTasks)
	handle("POST /api/v1/jobs/{id}/cancel", h.cancel)
	handle("POST /api/v1/jobs/{id}/pause", h.pause)
	handle("POST /api/v1/jobs/{id}/resume", h.resume)
	handle("POST /api/v1/jobs/{id}/promote", h.promote)
	handle("GET /api/v1/tasks/{id}", h.getTask)
	handle("POST /api/v1/tasks/{id}/retry", h.retryTask)
	handle("GET /api/v1/admin/queue", h.queue)
	handle("GET /api/v1/admin/queue/logs/stream", h.queueLogs)
	if h.scans != nil {
		handle("POST /api/v1/libraries/{id}/scan", h.startScan)
		handle("GET /api/v1/libraries/{id}/scan", h.latestScan)
	}
	if h.meta != nil {
		handle("POST /api/v1/libraries/{id}/metadata/refresh", h.startMetadata)
		handle("GET /api/v1/libraries/{id}/metadata/refresh", h.latestMetadata)
		if h.titles != nil {
			handle("POST /api/v1/metadata/{id}/refresh", h.refreshTitle)
		}
	}
	if h.reindex != nil {
		handle("POST /api/v1/admin/search/reindex", h.startReindex)
	}
	if h.libraries != nil {
		handle("GET /api/v1/libraries/{id}/files", h.libraryFiles)
	}
}

// --- wire shapes -----------------------------------------------------------------

// TaskCounts are a job's task counters: tasks ever added, finished without
// error (their rows are deleted), and failed.
type TaskCounts struct {
	Total  int `json:"total"`
	Done   int `json:"done"`
	Failed int `json:"failed"`
}

// JobJSON is the wire shape of a job.
type JobJSON struct {
	ID         string          `json:"id"`
	Kind       string          `json:"kind"`
	Key        string          `json:"key"`
	State      string          `json:"state"`
	Priority   string          `json:"priority"`
	CreatedBy  string          `json:"created_by,omitempty"`
	CreatedAt  time.Time       `json:"created_at"`
	StartedAt  time.Time       `json:"started_at,omitzero"`
	FinishedAt time.Time       `json:"finished_at,omitzero"`
	Tasks      TaskCounts      `json:"tasks"`
	Progress   json.RawMessage `json:"progress,omitempty"`
	Result     any             `json:"result,omitempty"`
	Warnings   []string        `json:"warnings,omitempty"`
	Error      string          `json:"error,omitempty"`
}

// startedJSON is a start route's answer: the job and whether it already
// existed and was raised instead of created.
type startedJSON struct {
	JobJSON
	Promoted bool `json:"promoted"`
}

// maxListedErrors caps the failures a job result lists, as before.
const maxListedErrors = 100

type metadataResultJSON struct {
	Matched     int      `json:"matched"`
	Unmatched   int      `json:"unmatched"`
	Skipped     int      `json:"skipped"`
	Changed     int      `json:"changed,omitempty"`
	Failed      int      `json:"failed"`
	Errors      []string `json:"errors"`
	ErrorsTotal int      `json:"errors_total"`
}

// Job renders j, reading what its result needs from the store: a scan's probe
// failures and a metadata job's errors come from the job's failed tasks.
func (h *Handler) Job(ctx context.Context, j tasks.Job) (JobJSON, error) {
	out := JobJSON{
		ID: j.ID, Kind: j.Kind, Key: j.Key, State: string(j.State), Priority: j.Priority.String(),
		CreatedBy: j.CreatedBy, CreatedAt: j.CreatedAt, StartedAt: j.StartedAt, FinishedAt: j.FinishedAt,
		Tasks:    TaskCounts{Total: j.TasksTotal, Done: j.TasksDone, Failed: j.TasksFailed},
		Progress: j.Progress, Error: j.Error,
	}
	if len(j.Warnings) > 0 {
		_ = json.Unmarshal(j.Warnings, &out.Warnings)
	}
	started := !j.StartedAt.IsZero() || !j.State.Active()
	switch j.Kind {
	case scan.JobKind:
		if started {
			res, err := scan.JobResult(ctx, h.sched.Store(), j)
			if err != nil {
				return JobJSON{}, err
			}
			out.Result = res
		}
	case metadata.JobKind:
		if started {
			res, err := h.metadataResult(ctx, j)
			if err != nil {
				return JobJSON{}, err
			}
			out.Result = res
		}
	default:
		if len(j.Result) > 0 {
			out.Result = j.Result
		}
	}
	return out, nil
}

func (h *Handler) metadataResult(ctx context.Context, j tasks.Job) (metadataResultJSON, error) {
	var c metadata.Counts
	if len(j.Result) > 0 {
		_ = json.Unmarshal(j.Result, &c)
	}
	res := metadataResultJSON{
		Matched: c.Matched, Unmatched: c.Unmatched, Skipped: c.Skipped, Changed: c.Changed,
		Failed: j.TasksFailed, Errors: []string{}, ErrorsTotal: j.TasksFailed,
	}
	if j.TasksFailed > 0 {
		failed, err := h.sched.Store().JobTasks(ctx, j.ID, tasks.TaskFailed, maxListedErrors)
		if err != nil {
			return metadataResultJSON{}, err
		}
		for _, t := range failed {
			res.Errors = append(res.Errors, t.LastError)
		}
	}
	return res, nil
}

// Summary counts the jobs by state and renders the newest `recent`, for the
// dashboard.
func (h *Handler) Summary(ctx context.Context, recent int) (running, paused, queued int, items []any, err error) {
	jobs, err := h.sched.Store().ListJobs(ctx)
	if err != nil {
		return 0, 0, 0, nil, err
	}
	for _, j := range jobs {
		switch j.State {
		case tasks.JobRunning:
			running++
		case tasks.JobPaused:
			paused++
		case tasks.JobQueued:
			queued++
		}
	}
	items = []any{}
	for _, j := range jobs[:min(recent, len(jobs))] {
		out, err := h.Job(ctx, j)
		if err != nil {
			return 0, 0, 0, nil, err
		}
		items = append(items, out)
	}
	return running, paused, queued, items, nil
}

// --- jobs ------------------------------------------------------------------------

func (h *Handler) list(w http.ResponseWriter, r *http.Request) error {
	var states []tasks.JobState
	if raw := r.URL.Query().Get("state"); raw != "" {
		for _, s := range strings.Split(raw, ",") {
			st := tasks.JobState(strings.TrimSpace(s))
			switch st {
			case tasks.JobQueued, tasks.JobRunning, tasks.JobPaused, tasks.JobCompleted, tasks.JobFailed, tasks.JobCanceled:
				states = append(states, st)
			default:
				return api.BadRequest("invalid_state", "state must be a comma-separated list of queued, running, paused, completed, failed, canceled")
			}
		}
	}
	jobs, err := h.sched.Store().ListJobs(r.Context(), states...)
	if err != nil {
		return err
	}
	items := make([]JobJSON, 0, len(jobs))
	for _, j := range jobs {
		out, err := h.Job(r.Context(), j)
		if err != nil {
			return err
		}
		items = append(items, out)
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": items})
	return nil
}

// loadJob reads the job named by the path, mapping a missing one to 404.
func (h *Handler) loadJob(r *http.Request) (tasks.Job, error) {
	j, err := h.sched.Store().GetJob(r.Context(), r.PathValue("id"))
	if errors.Is(err, tasks.ErrNotFound) {
		return tasks.Job{}, api.NotFound("job not found")
	}
	return j, err
}

func (h *Handler) get(w http.ResponseWriter, r *http.Request) error {
	j, err := h.loadJob(r)
	if err != nil {
		return err
	}
	out, err := h.Job(r.Context(), j)
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, out)
	return nil
}

// control runs one of cancel, pause and resume. ok says whether the job is in
// a state the action applies to; the action runs only then, and a race with a
// job that just ended (ErrJobInactive) is the same conflict.
func (h *Handler) control(w http.ResponseWriter, r *http.Request, code, msg string, ok func(tasks.JobState) bool,
	do func(ctx context.Context, id string) error) error {
	j, err := h.loadJob(r)
	if err != nil {
		return err
	}
	conflict := func(j tasks.Job) error {
		out, jerr := h.Job(r.Context(), j)
		if jerr != nil {
			return jerr
		}
		return api.Conflict(code, msg, j.State).WithDetails(out)
	}
	if !ok(j.State) {
		return conflict(j)
	}
	switch err := do(r.Context(), j.ID); {
	case errors.Is(err, tasks.ErrJobInactive):
		return conflict(j)
	case errors.Is(err, tasks.ErrNotFound):
		return api.NotFound("job not found")
	case err != nil:
		return err
	}
	// The work stops asynchronously, so the body is the job as it was when the
	// request arrived.
	out, err := h.Job(r.Context(), j)
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusAccepted, out)
	return nil
}

func (h *Handler) cancel(w http.ResponseWriter, r *http.Request) error {
	return h.control(w, r, "not_running", "job is already %s", tasks.JobState.Active, h.sched.CancelJob)
}

func (h *Handler) pause(w http.ResponseWriter, r *http.Request) error {
	return h.control(w, r, "not_running", "job is already %s",
		func(s tasks.JobState) bool { return s == tasks.JobQueued || s == tasks.JobRunning }, h.sched.PauseJob)
}

func (h *Handler) resume(w http.ResponseWriter, r *http.Request) error {
	return h.control(w, r, "not_paused", "job is %s, not paused",
		func(s tasks.JobState) bool { return s == tasks.JobPaused }, h.sched.ResumeJob)
}

type promoteRequest struct {
	Priority string `json:"priority"`
}

// promote raises an active job's priority, by default to requested. It never
// lowers it: a level at or below the job's is accepted and changes nothing.
func (h *Handler) promote(w http.ResponseWriter, r *http.Request) error {
	var req promoteRequest
	if r.ContentLength != 0 {
		if err := api.DecodeJSON(w, r, &req); err != nil {
			return err
		}
	}
	p := tasks.PriorityRequested
	if req.Priority != "" {
		var err error
		if p, err = tasks.ParsePriority(req.Priority); err != nil {
			return api.BadRequest("invalid_priority", "priority must be one of idle, background, normal, requested")
		}
	}
	j, err := h.loadJob(r)
	if err != nil {
		return err
	}
	if !j.State.Active() {
		out, jerr := h.Job(r.Context(), j)
		if jerr != nil {
			return jerr
		}
		return api.Conflict("not_running", "job is already %s", j.State).WithDetails(out)
	}
	switch err := h.sched.Promote(r.Context(), j.ID, p); {
	case errors.Is(err, tasks.ErrNotFound):
		return api.NotFound("job not found")
	case err != nil && !errors.Is(err, tasks.ErrJobInactive):
		return err
	}
	j, err = h.sched.Store().GetJob(r.Context(), j.ID)
	if err != nil {
		return err
	}
	out, err := h.Job(r.Context(), j)
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, out)
	return nil
}

// --- start routes ----------------------------------------------------------------

func createdBy(r *http.Request) string {
	if u, ok := identity.UserFrom(r.Context()); ok {
		return u.ID
	}
	return ""
}

func (h *Handler) accepted(w http.ResponseWriter, r *http.Request, location string, j tasks.Job, promoted bool, err error) error {
	if errors.Is(err, catalog.ErrNotFound) {
		return api.NotFound("library not found")
	}
	if err != nil {
		return err
	}
	out, err := h.Job(r.Context(), j)
	if err != nil {
		return err
	}
	w.Header().Set("Location", location)
	api.WriteJSON(w, http.StatusAccepted, startedJSON{JobJSON: out, Promoted: promoted})
	return nil
}

func (h *Handler) startScan(w http.ResponseWriter, r *http.Request) error {
	id := r.PathValue("id")
	j, promoted, err := h.scans.Start(r.Context(), id, createdBy(r))
	return h.accepted(w, r, "/api/v1/libraries/"+id+"/scan", j, promoted, err)
}

func (h *Handler) startMetadata(w http.ResponseWriter, r *http.Request) error {
	id := r.PathValue("id")
	j, promoted, err := h.meta.StartLibrary(r.Context(), id, tasks.PriorityRequested, createdBy(r))
	return h.accepted(w, r, "/api/v1/libraries/"+id+"/metadata/refresh", j, promoted, err)
}

func (h *Handler) startReindex(w http.ResponseWriter, r *http.Request) error {
	j, promoted, err := h.reindex.Start(r.Context(), createdBy(r))
	if err != nil {
		return err
	}
	return h.accepted(w, r, "/api/v1/jobs/"+j.ID, j, promoted, nil)
}

// latest answers with the newest job of a kind for a library. An unknown
// library and a library that never ran one are the same 404.
func (h *Handler) latest(w http.ResponseWriter, r *http.Request, kind, missing string) error {
	j, ok, err := h.sched.Store().LatestJob(r.Context(), kind, r.PathValue("id"))
	if err != nil {
		return err
	}
	if !ok {
		return api.NotFound("%s", missing)
	}
	out, err := h.Job(r.Context(), j)
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, out)
	return nil
}

func (h *Handler) latestScan(w http.ResponseWriter, r *http.Request) error {
	return h.latest(w, r, scan.JobKind, "no scan has run for this library")
}

func (h *Handler) latestMetadata(w http.ResponseWriter, r *http.Request) error {
	return h.latest(w, r, metadata.JobKind, "no metadata refresh has run for this library")
}

// refreshTitle queues one standalone refresh task for every movie or series
// that uses the stored provider record, at the requested level.
func (h *Handler) refreshTitle(w http.ResponseWriter, r *http.Request) error {
	id := r.PathValue("id")
	if _, err := h.titles.GetTitleMetadata(r.Context(), id); errors.Is(err, catalog.ErrNotFound) {
		return api.NotFound("title not found")
	} else if err != nil {
		return err
	}
	links, err := h.titles.TitleLinks(r.Context(), id)
	if err != nil {
		return err
	}
	queued := 0
	for _, l := range links {
		if l.OwnerKind != catalog.OwnerMovie && l.OwnerKind != catalog.OwnerSeries {
			continue
		}
		if err := h.meta.RefreshTitle(r.Context(), metadata.TitleRef{Kind: l.OwnerKind, ID: l.OwnerID}); err != nil {
			return err
		}
		queued++
	}
	if queued == 0 {
		return api.Conflict("not_in_library", "no library holds this title, so there is nothing to refresh")
	}
	api.WriteJSON(w, http.StatusAccepted, map[string]int{"queued": queued})
	return nil
}
