package libraries

import (
	"net/http"
	"path/filepath"
	"strings"

	"github.com/kownip/moss/internal/admin/fs"
	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
)

// maxImportItems caps one import request.
const maxImportItems = 200

// Statuses of one folder in an import.
const (
	importCreated = "created"
	importExists  = "exists"
	importFailed  = "failed"
)

type existingJSON struct {
	ID   string `json:"id"`
	Name string `json:"name"`
}

type candidateJSON struct {
	Name     string `json:"name"`
	RootPath string `json:"root_path"`
	// Kind is nil when the folder holds nothing to guess from.
	Kind            *string       `json:"kind"`
	Confidence      string        `json:"confidence,omitempty"`
	Reason          string        `json:"reason"`
	ExistingLibrary *existingJSON `json:"existing_library"`
	// Recommended is false for folders an import should leave out by default.
	Recommended bool   `json:"recommended"`
	Note        string `json:"note,omitempty"`
}

// importPreview serves GET /api/v1/libraries/import/preview: what a folder is
// (one library or a media root) and, for a media root, each subfolder with a
// guess at its kind. It writes nothing.
func (h *Handler) importPreview(w http.ResponseWriter, r *http.Request) error {
	if !fs.PeerLoopback(r.RemoteAddr) {
		return api.Errorf(http.StatusForbidden, "loopback_only",
			"the folder import is available only from a loopback address until accounts exist")
	}
	p := r.URL.Query().Get("path")
	if p == "" {
		return api.BadRequest("invalid_path", "path is required")
	}
	listing, err := h.dirs.List(p)
	if err != nil {
		return err
	}
	existing, err := h.store.ListLibraries(r.Context())
	if err != nil {
		return err
	}
	byRoot := make(map[string]catalog.Library, len(existing))
	for _, l := range existing {
		byRoot[l.RootPath] = l
	}

	shape, self := DetectShape(listing.Path)
	items := make([]candidateJSON, 0, len(listing.Entries))
	for _, e := range listing.Entries {
		if shape != ShapeCollection {
			break
		}
		c := candidateJSON{Name: e.Name, RootPath: e.Path, Recommended: true}
		if l, ok := byRoot[e.Path]; ok {
			c.ExistingLibrary = &existingJSON{ID: l.ID, Name: l.Name}
			c.Recommended, c.Note = false, "already a library"
		}
		switch {
		case strings.HasPrefix(e.Name, "."), strings.HasPrefix(e.Name, "_"):
			c.Recommended, c.Note = false, "hidden or underscore folder"
			c.Reason = "not looked into"
		default:
			g := GuessKind(e.Path)
			if g.Kind != "" {
				k := g.Kind
				c.Kind, c.Confidence = &k, g.Confidence
			} else if c.Note == "" {
				c.Recommended, c.Note = false, "no video files found"
			}
			c.Reason = g.Reason
			// Not sure it is a library, or not sure of its type: leave it
			// unselected and let the admin decide.
			switch {
			case g.Kind == "" || !c.Recommended:
			case g.Confidence == "low":
				c.Recommended, c.Note = false, "not sure of the type, check it"
			case !libraryLike(e.Path):
				c.Recommended, c.Note = false, "does not look like its own library, add it only if it is one"
			}
		}
		items = append(items, c)
	}
	out := map[string]any{
		"path": listing.Path, "name": filepath.Base(listing.Path), "shape": shape,
		"kind": nil, "reason": self.Reason, "existing_library": nil,
		"items": items, "truncated": listing.Truncated,
	}
	if self.Kind != "" {
		out["kind"], out["confidence"] = self.Kind, self.Confidence
	}
	if l, ok := byRoot[listing.Path]; ok {
		out["existing_library"] = existingJSON{ID: l.ID, Name: l.Name}
	}
	api.WriteJSON(w, http.StatusOK, out)
	return nil
}

type importItem struct {
	Name     string `json:"name"`
	Kind     string `json:"kind"`
	RootPath string `json:"root_path"`
}

type importRequest struct {
	Items         []importItem `json:"items"`
	ScanIntervalS *int         `json:"scan_interval_s"`
}

type importErrorJSON struct {
	Code    string `json:"code"`
	Message string `json:"message"`
}

type importResultJSON struct {
	Name     string           `json:"name"`
	RootPath string           `json:"root_path"`
	Status   string           `json:"status"`
	Library  *LibraryJSON     `json:"library,omitempty"`
	Error    *importErrorJSON `json:"error,omitempty"`
}

// importLibraries serves POST /api/v1/libraries/import: it creates one library
// per item with the same checks as a single create. A folder that fails does
// not stop the others; each gets its own result.
func (h *Handler) importLibraries(w http.ResponseWriter, r *http.Request) error {
	var req importRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	if n := len(req.Items); n == 0 || n > maxImportItems {
		return api.BadRequest("invalid_items", "items must hold 1 to %d folders", maxImportItems)
	}
	results := make([]importResultJSON, 0, len(req.Items))
	for _, it := range req.Items {
		res := importResultJSON{Name: it.Name, RootPath: it.RootPath}
		l, err := h.validate(r, createRequest{
			Name: it.Name, Kind: it.Kind, RootPath: it.RootPath, ScanIntervalS: req.ScanIntervalS,
		})
		if err == nil {
			err = h.store.CreateLibrary(r.Context(), &l)
		}
		if err != nil {
			res.Status, res.Error = importFailed, &importErrorJSON{Code: "internal_error", Message: "could not create the library"}
			if apiErr, ok := err.(*api.Error); ok {
				res.Error = &importErrorJSON{Code: apiErr.Code, Message: apiErr.Message}
				if apiErr.Code == "library_exists" {
					res.Status = importExists
				}
			} else {
				h.log.Error("libraries: import create", "path", it.RootPath, "error", err)
			}
			results = append(results, res)
			continue
		}
		j := ToJSON(l, &catalog.LibraryCounts{LibraryID: l.ID})
		res.Status, res.Library = importCreated, &j
		results = append(results, res)
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"results": results})
	return nil
}
