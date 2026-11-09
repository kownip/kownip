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

	"github.com/kownip/moss/internal/admin/fs"
	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/identity"
)

const maxNameLen = 200

type Handler struct {
	store *catalog.Store
	log   *slog.Logger
	del   *deleteConfig
	// access limits list and get to the libraries the user may see; nil
	// shows every library.
	access identity.Access
	// defaultScanInterval is the scan interval a create request gets when it
	// names none. Nil means manual scans.
	defaultScanInterval func() int
	// dirs lists the folders an import offers.
	dirs *fs.Service
}

// WithDefaultScanInterval sets the scan interval, in seconds, that a new
// library gets when its create request leaves scan_interval_s out. fn is read
// on every create, so a settings change applies at once.
func (h *Handler) WithDefaultScanInterval(fn func() int) *Handler {
	h.defaultScanInterval = fn
	return h
}

// WithAccess limits the library list and detail to what a lets the user see.
func (h *Handler) WithAccess(a identity.Access) *Handler {
	h.access = a
	return h
}

func New(store *catalog.Store, log *slog.Logger) *Handler {
	return &Handler{store: store, log: log, dirs: fs.NewService(fs.MaxEntries)}
}

func (h *Handler) Routes(r api.Router) {
	r.Handle("GET /api/v1/libraries", api.Handle(h.list, h.log))
	r.Handle("POST /api/v1/libraries", api.Handle(h.create, h.log))
	r.Handle("GET /api/v1/libraries/import/preview", api.Handle(h.importPreview, h.log))
	r.Handle("POST /api/v1/libraries/import", api.Handle(h.importLibraries, h.log))
	r.Handle("GET /api/v1/libraries/{id}", api.Handle(h.get, h.log))
	r.Handle("DELETE /api/v1/libraries/{id}", api.Handle(h.delete, h.log))
	r.Handle("PATCH /api/v1/libraries/{id}", api.Handle(h.patch, h.log))
}

// CountsJSON is the kind-specific count object of a library. Fields that do not
// apply to the library kind are omitted rather than sent as zero.
type CountsJSON struct {
	Movies    *int `json:"movies,omitempty"`
	Series    *int `json:"series,omitempty"`
	Seasons   *int `json:"seasons,omitempty"`
	Episodes  *int `json:"episodes,omitempty"`
	Files     int  `json:"files"`
	Unprobed  int  `json:"unprobed"`
	Unmatched int  `json:"unmatched"`
}

// LibraryJSON is the wire shape of a library. The dashboard reuses it so both
// endpoints stay in step.
type LibraryJSON struct {
	ID            string    `json:"id"`
	Name          string    `json:"name"`
	Kind          string    `json:"kind"`
	StorageType   string    `json:"storage_type"`
	RootPath      string    `json:"root_path"`
	ScanIntervalS int       `json:"scan_interval_s"`
	LastScanAt    time.Time `json:"last_scan_at,omitzero"`
	CreatedAt     time.Time `json:"created_at"`
	// AutoMetadata is the automatic-lookup switch: whether a scan hands new titles to the metadata lookup.
	AutoMetadata bool `json:"auto_metadata"`
	// CanDeleteFiles is whether the server can write to the library's folder, which deleting its files needs.
	CanDeleteFiles bool        `json:"can_delete_files"`
	Counts         *CountsJSON `json:"counts,omitempty"`
	SizeBytes      *int64      `json:"size_bytes,omitempty"`
}

// ToJSON renders l for the wire. counts may be nil, in which case counts and
// size_bytes are omitted; otherwise only the fields that apply to l.Kind are
// set.
func ToJSON(l catalog.Library, counts *catalog.LibraryCounts) LibraryJSON {
	out := LibraryJSON{
		ID: l.ID, Name: l.Name, Kind: l.Kind, StorageType: l.StorageType, RootPath: l.RootPath,
		ScanIntervalS: l.ScanIntervalS, LastScanAt: l.LastScanAt, CreatedAt: l.CreatedAt, AutoMetadata: l.AutoMetadata,
		CanDeleteFiles: canDeleteFiles(l.RootPath),
	}
	if counts == nil {
		return out
	}
	c := CountsJSON{Files: counts.Files, Unprobed: counts.Unprobed, Unmatched: counts.Unmatched}
	if l.Kind == catalog.KindShows {
		c.Series, c.Seasons, c.Episodes = &counts.Series, &counts.Seasons, &counts.Episodes
	} else {
		c.Movies = &counts.Movies
	}
	size := counts.SizeBytes
	out.Counts, out.SizeBytes = &c, &size
	return out
}

func (h *Handler) list(w http.ResponseWriter, r *http.Request) error {
	libs, err := h.store.ListLibraries(r.Context())
	if err != nil {
		return err
	}
	counts, err := h.store.LibraryCounts(r.Context())
	if err != nil {
		return err
	}
	byID := make(map[string]catalog.LibraryCounts, len(counts))
	for _, c := range counts {
		byID[c.LibraryID] = c
	}
	visible, err := identity.Visible(r.Context(), h.access)
	if err != nil {
		return err
	}
	items := make([]LibraryJSON, 0, len(libs))
	for _, l := range libs {
		if !visible(l.ID) {
			continue
		}
		c, ok := byID[l.ID]
		if !ok {
			c = catalog.LibraryCounts{LibraryID: l.ID}
		}
		items = append(items, ToJSON(l, &c))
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
	if ok, err := identity.CanSee(r.Context(), h.access, l.ID); err != nil {
		return err
	} else if !ok {
		return api.NotFound("library not found")
	}
	counts, err := h.store.LibraryCountsFor(r.Context(), l.ID)
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, ToJSON(l, &counts))
	return nil
}

type createRequest struct {
	Name          string `json:"name"`
	Kind          string `json:"kind"`
	RootPath      string `json:"root_path"`
	ScanIntervalS *int   `json:"scan_interval_s"`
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
	api.WriteJSON(w, http.StatusCreated, ToJSON(l, &catalog.LibraryCounts{LibraryID: l.ID}))
	return nil
}

func (h *Handler) validate(r *http.Request, req createRequest) (catalog.Library, error) {
	name := strings.TrimSpace(req.Name)
	if name == "" || utf8.RuneCountInString(name) > maxNameLen {
		return catalog.Library{}, api.BadRequest("invalid_name", "name is required and at most %d characters", maxNameLen)
	}
	switch req.Kind {
	case catalog.KindMovies, catalog.KindShows:
	default:
		return catalog.Library{}, api.BadRequest("invalid_kind", "kind must be %q or %q", catalog.KindMovies, catalog.KindShows)
	}
	scanInterval := 0
	if h.defaultScanInterval != nil {
		scanInterval = h.defaultScanInterval()
	}
	if req.ScanIntervalS != nil {
		scanInterval = *req.ScanIntervalS
	}
	if err := validateScanInterval(scanInterval); err != nil {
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
	return catalog.Library{Name: name, Kind: req.Kind, RootPath: root, ScanIntervalS: scanInterval}, nil
}
