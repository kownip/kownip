package server

import (
	"net/http"
	"path"
	"strings"

	"github.com/kownip/moss/internal/platform/api"
)

// mockDirs is the fake directory tree GET /api/v1/admin/fs browses: each
// directory with its subdirectories, sorted by name. The mock never reads the
// host filesystem, so the tree is the same in every scenario.
var mockDirs = map[string][]string{
	"/":                          {"home", "srv"},
	"/home":                      {"local"},
	"/home/local":                {},
	"/srv":                       {"backups", "media", "private"},
	"/srv/backups":               {},
	"/srv/media":                 {"movies", "music", "shows"},
	"/srv/media/movies":          {},
	"/srv/media/music":           {},
	"/srv/media/shows":           {"expanse", "severance"},
	"/srv/media/shows/expanse":   {},
	"/srv/media/shows/severance": {},
}

// mockFiles are paths that exist but are not directories.
var mockFiles = map[string]bool{
	"/srv/notes.txt":        true,
	"/srv/media/index.json": true,
}

// mockDenied are directories the process may not read.
var mockDenied = map[string]bool{
	"/srv/private": true,
}

// listDirectories serves GET /api/v1/admin/fs. The answer follows the real
// endpoint's codes, so a client's error handling can be exercised against the
// mock.
func (s *Server) listDirectories(w http.ResponseWriter, r *http.Request) error {
	p := "/"
	if q := r.URL.Query(); q.Has("path") {
		p = q.Get("path")
	}
	if strings.ContainsRune(p, 0) || !path.IsAbs(p) {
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

	entries := make([]map[string]string, 0, len(children))
	for _, name := range children {
		entries = append(entries, map[string]string{"name": name, "path": path.Join(p, name)})
	}
	var parent any
	if p != "/" {
		parent = path.Dir(p)
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{
		"path":      p,
		"parent":    parent,
		"entries":   entries,
		"truncated": false,
	})
	return nil
}
