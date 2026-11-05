package server

import (
	"errors"
	"fmt"
	"net/http"
	"path/filepath"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/kownip/moss/internal/mock/fixtures"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/jobs"
)

const (
	maxNameLen       = 200
	minScanIntervalS = 60
	maxScanIntervalS = 31536000
)

type createLibraryRequest struct {
	Name     string `json:"name"`
	Kind     string `json:"kind"`
	RootPath string `json:"root_path"`
	// ScanIntervalS is nil when the request leaves it out: the new library then
	// gets the MOSS_LIBRARY_SCAN_INTERVAL setting.
	ScanIntervalS *int `json:"scan_interval_s"`
}

type patchLibraryRequest struct {
	Name          *string `json:"name"`
	ScanIntervalS *int    `json:"scan_interval_s"`
}

func (s *Server) listLibraries(w http.ResponseWriter, r *http.Request) error {
	s.mu.RLock()
	defer s.mu.RUnlock()
	items := make([]fixtures.Library, 0, len(s.state.Libraries))
	for _, lib := range s.state.Libraries {
		if s.canSeeLocked(r, lib.ID) {
			items = append(items, lib)
		}
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": items})
	return nil
}

func (s *Server) getLibrary(w http.ResponseWriter, r *http.Request) error {
	s.mu.RLock()
	defer s.mu.RUnlock()
	lib := s.state.LibraryByID[r.PathValue("id")]
	if lib == nil || !s.canSeeLocked(r, lib.ID) {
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
	s.mu.Lock()
	defer s.mu.Unlock()
	lib, err := s.addLibraryLocked(req)
	if err != nil {
		return err
	}
	w.Header().Set("Location", "/api/v1/libraries/"+lib.ID)
	api.WriteJSON(w, http.StatusCreated, lib)
	return nil
}

// addLibraryLocked validates req and adds the library; s.mu must be held for
// writing. Both createLibrary and the folder import use it, as the real
// handlers share one validate.
func (s *Server) addLibraryLocked(req createLibraryRequest) (fixtures.Library, error) {
	name := strings.TrimSpace(req.Name)
	if name == "" || utf8.RuneCountInString(name) > maxNameLen {
		return fixtures.Library{}, api.BadRequest("invalid_name", "name is required and at most %d characters", maxNameLen)
	}
	if req.Kind != "movies" && req.Kind != "shows" {
		return fixtures.Library{}, api.BadRequest("invalid_kind", `kind must be "movies" or "shows"`)
	}
	scanInterval, err := s.libraryScanIntervalDefault()
	if err != nil {
		return fixtures.Library{}, err
	}
	if req.ScanIntervalS != nil {
		scanInterval = *req.ScanIntervalS
	}
	if err := validateScanInterval(scanInterval); err != nil {
		return fixtures.Library{}, err
	}
	if !filepath.IsAbs(req.RootPath) {
		return fixtures.Library{}, api.BadRequest("invalid_root_path", "root_path must be an absolute path")
	}
	root := filepath.Clean(req.RootPath)

	for i := range s.state.Libraries {
		if s.state.Libraries[i].RootPath != root {
			continue
		}
		return fixtures.Library{}, api.Conflict("library_exists", "library %q already uses this root_path", s.state.Libraries[i].Name).
			WithDetails(map[string]string{"library_id": s.state.Libraries[i].ID})
	}
	lib := fixtures.Library{
		ID:            fixtures.NewID(),
		Name:          name,
		Kind:          req.Kind,
		StorageType:   "local",
		RootPath:      root,
		ScanIntervalS: scanInterval,
		CreatedAt:     time.Now().UTC(),
	}
	s.state.Libraries = append(s.state.Libraries, lib)
	s.state.Rebuild()
	s.state.RefreshCounts()
	return *s.state.LibraryByID[lib.ID], nil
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
	if s.activeJob("scan", id) != nil || s.activeJob("metadata", id) != nil {
		return api.Conflict("library_busy", "a scan or metadata refresh is queued, running or paused")
	}
	// Count the library's files first; the mock has no disk, so delete_files only reports the figure.
	files := 0
	for _, m := range s.state.Movies {
		if m.LibraryID == id {
			files += len(m.Files)
		}
	}
	for _, ep := range s.state.EpisodeByID {
		if ep.LibraryID == id {
			files += len(ep.Files)
		}
	}
	// Drop the library's catalog entries; files on disk are irrelevant here.
	keptLibraries := s.state.Libraries[:0]
	for _, l := range s.state.Libraries {
		if l.ID != id {
			keptLibraries = append(keptLibraries, l)
		}
	}
	s.state.Libraries = keptLibraries
	delete(s.state.LibraryRoles, id)
	delete(s.state.LibraryUsers, id)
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
	s.state.Rebuild()
	s.state.RefreshCounts()
	if r.URL.Query().Get("delete_files") == "true" {
		api.WriteJSON(w, http.StatusOK, map[string]int{"files_deleted": files, "files_failed": 0, "directories_removed": 0})
		return nil
	}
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
	items := s.libraryItemsLocked(*lib)
	script := s.script(kind)
	var fn jobs.Func
	if kind == "scan" {
		fn = s.newScanJob(*lib, items, script)
	} else {
		fn = s.newMetadataJob(*lib, items, script)
	}
	job, err := s.runner.Start(kind, id, fn)
	if errors.Is(err, jobs.ErrAlreadyRunning) {
		return api.Conflict("already_running", "a %s is already queued, running or paused for this library", kind).
			WithDetails(jobSnapshot(job))
	}
	if err != nil {
		return fmt.Errorf("mock: start %s job: %w", kind, err)
	}
	path := "/api/v1/libraries/" + id + "/scan"
	if kind == "metadata" {
		path = "/api/v1/libraries/" + id + "/metadata/refresh"
	}
	w.Header().Set("Location", path)
	api.WriteJSON(w, http.StatusAccepted, jobSnapshot(job))
	return nil
}

// libraryItemsLocked returns how many movies or series a library holds. The
// fake jobs use it to scale their duration and item counts. Callers hold mu.
func (s *Server) libraryItemsLocked(lib fixtures.Library) int {
	counts := s.state.CountsFor(lib.ID)
	if lib.Kind == "shows" {
		if counts.Series != nil {
			return *counts.Series
		}
		return 0
	}
	if counts.Movies != nil {
		return *counts.Movies
	}
	return 0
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
	job, ok := s.latestJobFor(kind, id)
	if !ok {
		return api.NotFound("no %s has run for this library", kind)
	}
	api.WriteJSON(w, http.StatusOK, job)
	return nil
}
