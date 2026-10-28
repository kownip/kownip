package server

import (
	"net/http"
	"path/filepath"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/kownip/moss/internal/mock/fixtures"
	"github.com/kownip/moss/internal/platform/api"
)

const (
	maxNameLen       = 200
	minScanIntervalS = 60
	maxScanIntervalS = 31536000
)

type createLibraryRequest struct {
	Name          string `json:"name"`
	Kind          string `json:"kind"`
	RootPath      string `json:"root_path"`
	ScanIntervalS int    `json:"scan_interval_s"`
}

type patchLibraryRequest struct {
	Name          *string `json:"name"`
	ScanIntervalS *int    `json:"scan_interval_s"`
}

func (s *Server) listLibraries(w http.ResponseWriter, _ *http.Request) error {
	s.mu.RLock()
	defer s.mu.RUnlock()
	items := make([]fixtures.Library, 0, len(s.state.Libraries))
	items = append(items, s.state.Libraries...)
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": items})
	return nil
}

func (s *Server) getLibrary(w http.ResponseWriter, r *http.Request) error {
	s.mu.RLock()
	defer s.mu.RUnlock()
	lib := s.state.LibraryByID[r.PathValue("id")]
	if lib == nil {
		return api.NotFound("library not found")
	}
	api.WriteJSON(w, http.StatusOK, *lib)
	return nil
}

func (s *Server) createLibrary(w http.ResponseWriter, r *http.Request) error {
	var req createLibraryRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	name := strings.TrimSpace(req.Name)
	if name == "" || utf8.RuneCountInString(name) > maxNameLen {
		return api.BadRequest("invalid_name", "name is required and at most %d characters", maxNameLen)
	}
	if req.Kind != "movies" && req.Kind != "shows" {
		return api.BadRequest("invalid_kind", `kind must be "movies" or "shows"`)
	}
	if err := validateScanInterval(req.ScanIntervalS); err != nil {
		return err
	}
	if !filepath.IsAbs(req.RootPath) {
		return api.BadRequest("invalid_root_path", "root_path must be an absolute path")
	}
	root := filepath.Clean(req.RootPath)

	s.mu.Lock()
	defer s.mu.Unlock()
	for i := range s.state.Libraries {
		if s.state.Libraries[i].RootPath != root {
			continue
		}
		return api.Conflict("library_exists", "library %q already uses this root_path", s.state.Libraries[i].Name).
			WithDetails(map[string]string{"library_id": s.state.Libraries[i].ID})
	}
	lib := fixtures.Library{
		ID:            fixtures.NewID(),
		Name:          name,
		Kind:          req.Kind,
		StorageType:   "local",
		RootPath:      root,
		ScanIntervalS: req.ScanIntervalS,
		CreatedAt:     time.Now().UTC(),
	}
	s.state.Libraries = append(s.state.Libraries, lib)
	s.state.Rebuild()
	s.state.RefreshCounts()
	w.Header().Set("Location", "/api/v1/libraries/"+lib.ID)
	api.WriteJSON(w, http.StatusCreated, *s.state.LibraryByID[lib.ID])
	return nil
}

func (s *Server) patchLibrary(w http.ResponseWriter, r *http.Request) error {
	var req patchLibraryRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	if req.Name == nil && req.ScanIntervalS == nil {
		return api.BadRequest("empty_patch", "patch must set name or scan_interval_s")
	}
	name := ""
	if req.Name != nil {
		name = strings.TrimSpace(*req.Name)
		if name == "" || utf8.RuneCountInString(name) > maxNameLen {
			return api.BadRequest("invalid_name", "name is required and at most %d characters", maxNameLen)
		}
	}
	if req.ScanIntervalS != nil {
		if err := validateScanInterval(*req.ScanIntervalS); err != nil {
			return err
		}
	}

	s.mu.Lock()
	defer s.mu.Unlock()
	lib := s.state.LibraryByID[r.PathValue("id")]
	if lib == nil {
		return api.NotFound("library not found")
	}
	if req.Name != nil {
		lib.Name = name
	}
	if req.ScanIntervalS != nil {
		lib.ScanIntervalS = *req.ScanIntervalS
	}
	api.WriteJSON(w, http.StatusOK, *lib)
	return nil
}

func (s *Server) deleteLibrary(w http.ResponseWriter, r *http.Request) error {
	id := r.PathValue("id")
	s.mu.Lock()
	defer s.mu.Unlock()
	lib := s.state.LibraryByID[id]
	if lib == nil {
		return api.NotFound("library not found")
	}
	if s.activeJobLocked(id, "scan") != nil || s.activeJobLocked(id, "metadata") != nil {
		return api.Conflict("library_busy", "a scan or metadata refresh is queued or running")
	}
	// Drop the library's catalog entries; files on disk are irrelevant here.
	keptLibraries := s.state.Libraries[:0]
	for _, l := range s.state.Libraries {
		if l.ID != id {
			keptLibraries = append(keptLibraries, l)
		}
	}
	s.state.Libraries = keptLibraries
	keptMovies := s.state.Movies[:0]
	for _, m := range s.state.Movies {
		if m.LibraryID != id {
			keptMovies = append(keptMovies, m)
		}
	}
	s.state.Movies = keptMovies
	keptSeries := s.state.Series[:0]
	for _, ser := range s.state.Series {
		if ser.LibraryID != id {
			keptSeries = append(keptSeries, ser)
		}
	}
	s.state.Series = keptSeries
	for epID, ep := range s.state.EpisodeByID {
		if ep.LibraryID == id {
			delete(s.state.EpisodeByID, epID)
			delete(s.state.Progress, epID)
		}
	}
	for movieID, movie := range s.state.MovieByID {
		if movie.LibraryID == id {
			delete(s.state.Progress, movieID)
		}
	}
	now := time.Now().UTC()
	for i := range s.state.Jobs {
		job := &s.state.Jobs[i]
		if job.Key == id && isActive(job.State) {
			job.State = fixtures.StateCanceled
			job.FinishedAt = &now
		}
	}
	s.state.Rebuild()
	s.state.RefreshCounts()
	w.WriteHeader(http.StatusNoContent)
	return nil
}

func validateScanInterval(n int) error {
	if n == 0 || (n >= minScanIntervalS && n <= maxScanIntervalS) {
		return nil
	}
	return api.BadRequest("invalid_scan_interval",
		"scan_interval_s must be 0 (manual scans) or between %d and %d seconds", minScanIntervalS, maxScanIntervalS)
}

// --- jobs started from a library ---------------------------------------

func (s *Server) startScan(w http.ResponseWriter, r *http.Request) error {
	return s.startJob(w, r, "scan")
}

func (s *Server) startMetadataRefresh(w http.ResponseWriter, r *http.Request) error {
	return s.startJob(w, r, "metadata")
}

func (s *Server) startJob(w http.ResponseWriter, r *http.Request, kind string) error {
	id := r.PathValue("id")
	s.mu.Lock()
	defer s.mu.Unlock()
	lib := s.state.LibraryByID[id]
	if lib == nil {
		return api.NotFound("library not found")
	}
	if kind == "metadata" && lib.Kind != "movies" && lib.Kind != "shows" {
		return api.BadRequest("unsupported_library", "metadata refresh supports movies and shows libraries only")
	}
	if running := s.activeJobLocked(id, kind); running != nil {
		return api.Conflict("already_running", "a %s is already queued, running or paused for this library", kind).
			WithDetails(running)
	}
	now := time.Now().UTC()
	job := fixtures.Job{
		ID:        fixtures.NewID(),
		Kind:      kind,
		Key:       id,
		State:     fixtures.StateRunning,
		CreatedAt: now,
		StartedAt: &now,
	}
	if kind == "scan" {
		job.Progress = map[string]any{"phase": "walking", "found": 0, "to_probe": 0, "probed": 0}
	} else {
		job.Progress = map[string]any{"done": 0, "total": 0}
	}
	s.state.Jobs = append(s.state.Jobs, job)
	path := "/api/v1/libraries/" + id + "/scan"
	if kind == "metadata" {
		path = "/api/v1/libraries/" + id + "/metadata/refresh"
	}
	w.Header().Set("Location", path)
	api.WriteJSON(w, http.StatusAccepted, job)
	return nil
}

func (s *Server) latestScan(w http.ResponseWriter, r *http.Request) error {
	return s.latestJob(w, r, "scan")
}

func (s *Server) latestMetadataRefresh(w http.ResponseWriter, r *http.Request) error {
	return s.latestJob(w, r, "metadata")
}

func (s *Server) latestJob(w http.ResponseWriter, r *http.Request, kind string) error {
	id := r.PathValue("id")
	s.mu.RLock()
	defer s.mu.RUnlock()
	if s.state.LibraryByID[id] == nil {
		return api.NotFound("library not found")
	}
	var newest *fixtures.Job
	for i := range s.state.Jobs {
		job := &s.state.Jobs[i]
		if job.Key != id || job.Kind != kind {
			continue
		}
		if newest == nil || job.CreatedAt.After(newest.CreatedAt) {
			newest = job
		}
	}
	if newest == nil {
		return api.NotFound("no %s has run for this library", kind)
	}
	api.WriteJSON(w, http.StatusOK, *newest)
	return nil
}

func (s *Server) activeJobLocked(libraryID, kind string) *fixtures.Job {
	for i := range s.state.Jobs {
		job := &s.state.Jobs[i]
		if job.Key != libraryID || job.Kind != kind {
			continue
		}
		if job.State == fixtures.StateQueued || job.State == fixtures.StateRunning || job.State == fixtures.StatePaused {
			return job
		}
	}
	return nil
}
