package libraries

import (
	"errors"
	"io/fs"
	"net/http"
	"os"
	"path/filepath"
	"strings"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
)

// Busy reports whether a scan or metadata refresh is queued, running or paused for the
// library.
type Busy interface {
	Busy(libraryID string) bool
}

// Invalidator drops cached state belonging to a vod file id.
type Invalidator interface {
	Invalidate(id string)
}

type deleteConfig struct {
	busy    Busy
	inv     Invalidator
	dataDir string
}

// WithDelete enables DELETE /api/v1/libraries/{id}. The handler invalidates
// every removed file and deletes the library's downloaded images below
// dataDir after the catalog transaction commits.
func (h *Handler) WithDelete(busy Busy, inv Invalidator, dataDir string) *Handler {
	h.del = &deleteConfig{busy: busy, inv: inv, dataDir: dataDir}
	return h
}

func (h *Handler) delete(w http.ResponseWriter, r *http.Request) error {
	cfg := h.del
	if cfg == nil {
		return api.Errorf(http.StatusNotImplemented, "not_implemented", "deleting libraries is not configured")
	}
	id := r.PathValue("id")

	if _, err := h.store.GetLibrary(r.Context(), id); err != nil {
		if errors.Is(err, catalog.ErrNotFound) {
			return api.NotFound("library not found")
		}
		return err
	}
	if cfg.busy != nil && cfg.busy.Busy(id) {
		return api.Conflict("library_busy", "a scan or metadata refresh is queued, running or paused")
	}

	deleted, err := h.store.DeleteLibrary(r.Context(), id)
	if errors.Is(err, catalog.ErrNotFound) {
		return api.NotFound("library not found")
	}
	if err != nil {
		return err
	}

	if cfg.inv != nil {
		for _, fileID := range deleted.FileIDs {
			cfg.inv.Invalidate(fileID)
		}
	}
	h.removeImages(cfg.dataDir, deleted.ImagePaths)

	w.WriteHeader(http.StatusNoContent)
	return nil
}

// removeImages deletes image files recorded relative to dataDir. A failure
// leaves the catalog already updated, so it is logged instead of failing the
// request.
func (h *Handler) removeImages(dataDir string, paths []string) {
	for _, rel := range paths {
		p, ok := imagePath(dataDir, rel)
		if !ok {
			h.log.Warn("libraries: image path escapes data directory", "path", rel)
			continue
		}
		if err := os.Remove(p); err != nil && !errors.Is(err, fs.ErrNotExist) {
			h.log.Warn("libraries: remove image", "path", p, "error", err)
		}
	}
}

// imagePath joins rel to dataDir and reports false when rel would leave it.
func imagePath(dataDir, rel string) (string, bool) {
	if rel == "" {
		return "", false
	}
	for _, part := range strings.Split(filepath.ToSlash(rel), "/") {
		if part == ".." {
			return "", false
		}
	}
	root := filepath.Clean(dataDir)
	p := filepath.Clean(filepath.Join(root, filepath.FromSlash(rel)))
	if p != root && !strings.HasPrefix(p, root+string(filepath.Separator)) {
		return "", false
	}
	return p, true
}
