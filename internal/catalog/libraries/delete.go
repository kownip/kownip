package libraries

import (
	"errors"
	"io/fs"
	"net/http"
	"os"
	"path/filepath"
	"sort"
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

	lib, err := h.store.GetLibrary(r.Context(), id)
	if err != nil {
		if errors.Is(err, catalog.ErrNotFound) {
			return api.NotFound("library not found")
		}
		return err
	}
	deleteFiles := r.URL.Query().Get("delete_files") == "true"
	if deleteFiles && !safeRoot(lib.RootPath) {
		return api.Errorf(http.StatusBadRequest, "unsafe_root", "files are only deleted from a folder at least one level below the top of the disk")
	}
	if deleteFiles && !canDeleteFiles(lib.RootPath) {
		return api.Errorf(http.StatusForbidden, "files_not_writable", "the server cannot write to the library's folder, so it cannot delete its files")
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

	if !deleteFiles {
		w.WriteHeader(http.StatusNoContent)
		return nil
	}
	api.WriteJSON(w, http.StatusOK, h.removeMedia(lib.RootPath, deleted.FilePaths))
	return nil
}

// FilesDeleted is what deleting a library's files from disk removed.
type FilesDeleted struct {
	FilesDeleted       int `json:"files_deleted"`
	FilesFailed        int `json:"files_failed"`
	DirectoriesRemoved int `json:"directories_removed"`
}

// safeRoot reports whether a library root may have files deleted below it: an absolute path
// that is not the top of the disk.
func safeRoot(root string) bool {
	c := filepath.Clean(root)
	return filepath.IsAbs(c) && c != filepath.Dir(c)
}

// removeMedia deletes the library's tracked video files from disk, then the folders they leave
// empty. Only paths the catalog recorded are touched, and each must stay inside root once
// symlinks are resolved. The root itself is never removed, and a folder that still holds
// anything else is left alone. The catalog is already updated, so failures are counted and
// logged rather than failing the request.
func (h *Handler) removeMedia(root string, rels []string) FilesDeleted {
	var out FilesDeleted
	realRoot, err := filepath.EvalSymlinks(filepath.Clean(root))
	if err != nil {
		h.log.Warn("libraries: resolve library root", "root", root, "error", err)
		out.FilesFailed = len(rels)
		return out
	}
	dirs := map[string]struct{}{}
	for _, rel := range rels {
		p, err := mediaPath(realRoot, rel)
		if errors.Is(err, errAlreadyGone) {
			continue
		}
		if err != nil {
			h.log.Warn("libraries: file path escapes library root", "root", root, "path", rel)
			out.FilesFailed++
			continue
		}
		if err := os.Remove(p); err != nil {
			if errors.Is(err, fs.ErrNotExist) {
				continue
			}
			h.log.Warn("libraries: remove media file", "path", p, "error", err)
			out.FilesFailed++
			continue
		}
		out.FilesDeleted++
		for d := filepath.Dir(p); d != realRoot && strings.HasPrefix(d, realRoot+string(filepath.Separator)); d = filepath.Dir(d) {
			dirs[d] = struct{}{}
		}
	}
	// Deepest first, so a parent is only tried once its children are gone. os.Remove refuses a
	// folder that is not empty, which is the guard.
	ordered := make([]string, 0, len(dirs))
	for d := range dirs {
		ordered = append(ordered, d)
	}
	sort.Slice(ordered, func(i, j int) bool { return len(ordered[i]) > len(ordered[j]) })
	for _, d := range ordered {
		if os.Remove(d) == nil {
			out.DirectoriesRemoved++
		}
	}
	return out
}

var (
	errOutsideRoot = errors.New("path leaves the library root")
	errAlreadyGone = errors.New("folder no longer exists")
)

// mediaPath joins rel to the resolved library root. It fails with errOutsideRoot when the result
// would leave it, by a ".." part or by a symlinked folder on the way, and with errAlreadyGone when
// the folder is missing already, so there is nothing to delete.
func mediaPath(realRoot, rel string) (string, error) {
	if rel == "" || filepath.IsAbs(rel) {
		return "", errOutsideRoot
	}
	for _, part := range strings.Split(filepath.ToSlash(rel), "/") {
		if part == ".." {
			return "", errOutsideRoot
		}
	}
	p := filepath.Join(realRoot, filepath.FromSlash(rel))
	dir, err := filepath.EvalSymlinks(filepath.Dir(p))
	if errors.Is(err, fs.ErrNotExist) {
		return "", errAlreadyGone
	}
	if err != nil {
		return "", err
	}
	if dir != realRoot && !strings.HasPrefix(dir, realRoot+string(filepath.Separator)) {
		return "", errOutsideRoot
	}
	return filepath.Join(dir, filepath.Base(p)), nil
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
