package jobs

import (
	"net/http"
	"net/url"
	"strconv"

	"github.com/kownip/moss/internal/platform/api"
)

const (
	defaultLogLimit = 100
	maxLogLimit     = 500
)

// Routes registers the endpoints that list, inspect and control jobs of every
// kind. Features add their own routes for starting and typed status.
func (r *Runner) Routes(rt api.Router) {
	rt.Handle("GET /api/v1/jobs", api.Handle(r.handleList, r.Logger))
	rt.Handle("GET /api/v1/jobs/{id}", api.Handle(r.handleGet, r.Logger))
	rt.Handle("GET /api/v1/jobs/{id}/logs", api.Handle(r.handleLogs, r.Logger))
	rt.Handle("POST /api/v1/jobs/{id}/cancel", api.Handle(r.handleCancel, r.Logger))
	rt.Handle("POST /api/v1/jobs/{id}/pause", api.Handle(r.handlePause, r.Logger))
	rt.Handle("POST /api/v1/jobs/{id}/resume", api.Handle(r.handleResume, r.Logger))
}

func (r *Runner) handleList(w http.ResponseWriter, _ *http.Request) error {
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": r.List()})
	return nil
}

func (r *Runner) handleGet(w http.ResponseWriter, req *http.Request) error {
	job, ok := r.Get(req.PathValue("id"))
	if !ok {
		return api.NotFound("job not found")
	}
	api.WriteJSON(w, http.StatusOK, job)
	return nil
}

// handleLogs serves one page of a job's log ring. Clients poll with the
// previous response's next value as after.
func (r *Runner) handleLogs(w http.ResponseWriter, req *http.Request) error {
	id := req.PathValue("id")
	// Parse the query ourselves so a malformed one is a 400 instead of
	// silently falling back to the defaults.
	query, err := url.ParseQuery(req.URL.RawQuery)
	var after int64
	var limit int
	var badQuery error
	if err != nil {
		badQuery = api.BadRequest("invalid_query_string", "the query string is malformed")
	} else if after, err = parseAfter(query.Get("after")); err != nil {
		badQuery = err
	} else if limit, err = parseLogLimit(query.Get("limit")); err != nil {
		badQuery = err
	}
	// One lookup answers both questions: an unknown id is a 404 even when the
	// query is also bad, and a job pruned between the two old calls no longer
	// turns into an empty 200.
	page, ok := r.Logs(id, after, limit)
	if !ok {
		return api.NotFound("job not found")
	}
	if badQuery != nil {
		return badQuery
	}
	api.WriteJSON(w, http.StatusOK, page)
	return nil
}

func parseAfter(raw string) (int64, error) {
	if raw == "" {
		return 0, nil
	}
	n, err := strconv.ParseInt(raw, 10, 64)
	if err != nil || n < 0 {
		return 0, api.BadRequest("invalid_after", "after must be a non-negative integer")
	}
	return n, nil
}

func parseLogLimit(raw string) (int, error) {
	if raw == "" {
		return defaultLogLimit, nil
	}
	n, err := strconv.Atoi(raw)
	if err != nil || n < 1 || n > maxLogLimit {
		return 0, api.BadRequest("invalid_limit", "limit must be between 1 and %d", maxLogLimit)
	}
	return n, nil
}

func (r *Runner) handleCancel(w http.ResponseWriter, req *http.Request) error {
	id := req.PathValue("id")
	job, ok := r.Get(id)
	if !ok {
		return api.NotFound("job not found")
	}
	if !r.Cancel(id) {
		return api.Conflict("not_running", "job is already %s", job.State).WithDetails(job)
	}
	// Cancellation is asynchronous: the job leaves "running" once it stops.
	api.WriteJSON(w, http.StatusAccepted, job)
	return nil
}

func (r *Runner) handlePause(w http.ResponseWriter, req *http.Request) error {
	id := req.PathValue("id")
	job, ok := r.Get(id)
	if !ok {
		return api.NotFound("job not found")
	}
	if !r.Pause(id) {
		return api.Conflict("not_running", "job is already %s", job.State).WithDetails(job)
	}
	// Pausing a running job is asynchronous: it becomes "paused" once it stops.
	api.WriteJSON(w, http.StatusAccepted, job)
	return nil
}

func (r *Runner) handleResume(w http.ResponseWriter, req *http.Request) error {
	id := req.PathValue("id")
	job, ok := r.Get(id)
	if !ok {
		return api.NotFound("job not found")
	}
	if !r.Resume(id) {
		return api.Conflict("not_paused", "job is %s, not paused", job.State).WithDetails(job)
	}
	api.WriteJSON(w, http.StatusAccepted, job)
	return nil
}
