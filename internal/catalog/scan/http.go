package scan

import (
	"errors"
	"net/http"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/jobs"
)

// Routes registers the scan endpoints of a library.
func (m *Manager) Routes(r api.Router) {
	r.Handle("POST /api/v1/libraries/{id}/scan", api.Handle(m.handleStart, m.scanner.Logger))
	r.Handle("GET /api/v1/libraries/{id}/scan", api.Handle(m.handleLatest, m.scanner.Logger))
}

// handleStart begins a scan and returns the job at once (202). A scan already
// queued, running or paused for the library is a 409 carrying that job, so a
// client can follow it instead of starting another.
func (m *Manager) handleStart(w http.ResponseWriter, r *http.Request) error {
	id := r.PathValue("id")
	job, err := m.Start(r.Context(), id)
	switch {
	case errors.Is(err, ErrAlreadyRunning):
		return api.Conflict("already_running", "a scan is already queued, running or paused for this library").WithDetails(job)
	case errors.Is(err, catalog.ErrNotFound):
		return api.NotFound("library not found")
	case errors.Is(err, jobs.ErrClosed):
		return api.Errorf(http.StatusServiceUnavailable, "shutting_down", "the server is shutting down")
	case err != nil:
		return err
	}
	w.Header().Set("Location", "/api/v1/libraries/"+id+"/scan")
	api.WriteJSON(w, http.StatusAccepted, job)
	return nil
}

// handleLatest reports the most recent scan of the library, running or done.
func (m *Manager) handleLatest(w http.ResponseWriter, r *http.Request) error {
	job, ok := m.Latest(r.PathValue("id"))
	if !ok {
		return api.NotFound("no scan has run for this library")
	}
	api.WriteJSON(w, http.StatusOK, job)
	return nil
}
