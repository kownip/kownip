package server

import (
	"net/http"
	"path"
	"strings"

	"github.com/kownip/moss/internal/platform/api"
)

const maxImportItems = 200

// mockKinds is what the preview guesses for folders of the fake tree in
// mockDirs. A folder missing here has no video, like /srv/media/music.
var mockKinds = map[string]struct{ kind, confidence, reason string }{
	"/srv/media/movies":        {"movies", "high", "38 of 40 sampled folders hold only a few video files each (one folder per film)"},
	"/srv/media/shows":         {"shows", "high", "40 of 40 sampled folders hold Season folders, episode numbers or nested folders of video"},
	"/srv/media/shows/expanse": {"shows", "high", "contains Season folders, so it is a single show"},
	"/srv/media/shows/severance": {"shows", "medium",
		"mixed: 5 of 6 sampled folders look like shows, but the rest do not"},
}

// previewLibraryImport serves GET /api/v1/libraries/import/preview over the
// fake directory tree.
func (s *Server) previewLibraryImport(w http.ResponseWriter, r *http.Request) error {
	p := r.URL.Query().Get("path")
	if p == "" || strings.ContainsRune(p, 0) || !path.IsAbs(p) {
		return api.BadRequest("invalid_path", "path must be absolute")
	}
	p = path.Clean(p)
	if mockFiles[p] {
		return api.BadRequest("not_a_directory", "%s is not a directory", p)
	}
	if mockDenied[p] {
		return api.Errorf(http.StatusForbidden, "permission_denied", "permission denied: %s", p)
	}
	children, ok := mockDirs[p]
	if !ok {
		return api.Errorf(http.StatusNotFound, "path_not_found", "no such directory: %s", p)
	}

	s.mu.RLock()
	defer s.mu.RUnlock()
	self := map[string]any{"kind": nil, "reason": "no video files found", "existing_library": nil}
	shape := "empty"
	if g, ok := mockKinds[p]; ok {
		shape = "library"
		self["kind"], self["confidence"], self["reason"] = g.kind, g.confidence, g.reason
	}
	if p == "/srv/media" {
		shape = "collection"
		self["kind"], self["confidence"], self["reason"] = "shows", "low", "mixed: 2 of 3 sampled folders look like shows, but the rest do not"
	}
	for i := range s.state.Libraries {
		if l := s.state.Libraries[i]; l.RootPath == p {
			self["existing_library"] = map[string]string{"id": l.ID, "name": l.Name}
		}
	}
	items := make([]map[string]any, 0, len(children))
	for _, name := range children {
		if shape != "collection" {
			break
		}
		full := path.Join(p, name)
		it := map[string]any{
			"name": name, "root_path": full, "kind": nil, "reason": "no video files found",
			"existing_library": nil, "recommended": false, "note": "no video files found",
		}
		if g, ok := mockKinds[full]; ok {
			it["kind"], it["confidence"], it["reason"], it["recommended"] = g.kind, g.confidence, g.reason, true
			delete(it, "note")
		}
		for i := range s.state.Libraries {
			if l := s.state.Libraries[i]; l.RootPath == full {
				it["existing_library"] = map[string]string{"id": l.ID, "name": l.Name}
				it["recommended"], it["note"] = false, "already a library"
			}
		}
		items = append(items, it)
	}
	self["path"], self["name"], self["shape"] = p, path.Base(p), shape
	self["items"], self["truncated"] = items, false
	api.WriteJSON(w, http.StatusOK, self)
	return nil
}

// importLibraries serves POST /api/v1/libraries/import.
func (s *Server) importLibraries(w http.ResponseWriter, r *http.Request) error {
	var req struct {
		Items []struct {
			Name     string `json:"name"`
			Kind     string `json:"kind"`
			RootPath string `json:"root_path"`
		} `json:"items"`
		ScanIntervalS *int `json:"scan_interval_s"`
	}
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	if n := len(req.Items); n == 0 || n > maxImportItems {
		return api.BadRequest("invalid_items", "items must hold 1 to %d folders", maxImportItems)
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	results := make([]map[string]any, 0, len(req.Items))
	for _, it := range req.Items {
		res := map[string]any{"name": it.Name, "root_path": it.RootPath}
		lib, err := s.addLibraryLocked(createLibraryRequest{
			Name: it.Name, Kind: it.Kind, RootPath: it.RootPath, ScanIntervalS: req.ScanIntervalS,
		})
		if err != nil {
			apiErr, ok := err.(*api.Error)
			if !ok {
				return err
			}
			res["status"] = "failed"
			if apiErr.Code == "library_exists" {
				res["status"] = "exists"
			}
			res["error"] = map[string]string{"code": apiErr.Code, "message": apiErr.Message}
		} else {
			res["status"], res["library"] = "created", lib
		}
		results = append(results, res)
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"results": results})
	return nil
}
