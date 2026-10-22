package jobs

import (
	"net/http"

	"github.com/kownip/moss/internal/platform/api"
)

// Routes registers the endpoints that list, inspect and cancel jobs of every
// kind. Features add their own routes for starting and typed status.
func (r *Runner) Routes(rt api.Router) {
	rt.Handle("GET /api/v1/jobs", api.Handle(r.handleList, r.Logger))
	rt.Handle("GET /api/v1/jobs/{id}", api.Handle(r.handleGet, r.Logger))
	rt.Handle("POST /api/v1/jobs/{id}/cancel", api.Handle(r.handleCancel, r.Logger))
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
