// Package libraries serves the library endpoints: listing, creating and
// reading libraries. Scanning and metadata refreshes have their own routes in
// the scan and metadata packages.
package libraries

import (
	"errors"
	"log/slog"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
)

const maxNameLen = 200

type Handler struct {
	store *catalog.Store
	log   *slog.Logger
	del   *deleteConfig
}

func New(store *catalog.Store, log *slog.Logger) *Handler {
	return &Handler{store: store, log: log}
}

func (h *Handler) Routes(r api.Router) {
	r.Handle("GET /api/v1/libraries", api.Handle(h.list, h.log))
	r.Handle("POST /api/v1/libraries", api.Handle(h.create, h.log))
	r.Handle("GET /api/v1/libraries/{id}", api.Handle(h.get, h.log))
	r.Handle("DELETE /api/v1/libraries/{id}", api.Handle(h.delete, h.log))
	r.Handle("PATCH /api/v1/libraries/{id}", api.Handle(h.patch, h.log))
}

type library struct {
	ID            string    `json:"id"`
	Name          string    `json:"name"`
	Kind          string    `json:"kind"`
	StorageType   string    `json:"storage_type"`
	RootPath      string    `json:"root_path"`
	ScanIntervalS int       `json:"scan_interval_s"`
	LastScanAt    time.Time `json:"last_scan_at,omitzero"`
	CreatedAt     time.Time `json:"created_at"`
}

func toJSON(l catalog.Library) library {
	return library{
		ID: l.ID, Name: l.Name, Kind: l.Kind, StorageType: l.StorageType, RootPath: l.RootPath,
		ScanIntervalS: l.ScanIntervalS, LastScanAt: l.LastScanAt, CreatedAt: l.CreatedAt,
	}
}

func (h *Handler) list(w http.ResponseWriter, r *http.Request) error {
	libs, err := h.store.ListLibraries(r.Context())
	if err != nil {
		return err
	}
	items := make([]library, 0, len(libs))
	for _, l := range libs {
		items = append(items, toJSON(l))
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": items})
	return nil
}

func (h *Handler) get(w http.ResponseWriter, r *http.Request) error {
	l, err := h.store.GetLibrary(r.Context(), r.PathValue("id"))
	if errors.Is(err, catalog.ErrNotFound) {
		return api.NotFound("library not found")
	}
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, toJSON(l))
	return nil
}

type createRequest struct {
	Name          string `json:"name"`
	Kind          string `json:"kind"`
	RootPath      string `json:"root_path"`
	ScanIntervalS int    `json:"scan_interval_s"`
}

func (h *Handler) create(w http.ResponseWriter, r *http.Request) error {
	var req createRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	l, err := h.validate(r, req)
	if err != nil {
		return err
	}
	if err := h.store.CreateLibrary(r.Context(), &l); err != nil {
		return err
	}
	w.Header().Set("Location", "/api/v1/libraries/"+l.ID)
	api.WriteJSON(w, http.StatusCreated, toJSON(l))
	return nil
}

func (h *Handler) validate(r *http.Request, req createRequest) (catalog.Library, error) {
	name := strings.TrimSpace(req.Name)
	if name == "" || utf8.RuneCountInString(name) > maxNameLen {
		return catalog.Library{}, api.BadRequest("invalid_name", "name is required and at most %d characters", maxNameLen)
	}
	switch req.Kind {
	case catalog.KindMovies:
	case catalog.KindShows:
		return catalog.Library{}, api.BadRequest("unsupported_kind", "shows libraries are not supported yet")
	default:
		return catalog.Library{}, api.BadRequest("invalid_kind", "kind must be %q", catalog.KindMovies)
	}
	if err := validateScanInterval(req.ScanIntervalS); err != nil {
		return catalog.Library{}, err
	}

	if !filepath.IsAbs(req.RootPath) {
		return catalog.Library{}, api.BadRequest("invalid_root_path", "root_path must be an absolute path")
	}
	root := filepath.Clean(req.RootPath)
	if st, err := os.Stat(root); err != nil || !st.IsDir() {
		return catalog.Library{}, api.BadRequest("invalid_root_path", "root_path is not an existing directory")
	}

	existing, err := h.store.ListLibraries(r.Context())
	if err != nil {
		return catalog.Library{}, err
	}
	for _, e := range existing {
		if e.RootPath == root {
			return catalog.Library{}, api.Conflict("library_exists", "library %q already uses this root_path", e.Name).
				WithDetails(map[string]string{"library_id": e.ID})
		}
	}
	return catalog.Library{Name: name, Kind: req.Kind, RootPath: root, ScanIntervalS: req.ScanIntervalS}, nil
}
