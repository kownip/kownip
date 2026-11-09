package libraries

import (
	"errors"
	"net/http"
	"strings"
	"unicode/utf8"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
)

const (
	minScanIntervalS = 60
	maxScanIntervalS = 31536000 // one year
)

// validateScanInterval reports whether n is a supported scan interval: 0
// disables periodic scans, otherwise the interval must be at least a minute and
// at most a year.
func validateScanInterval(n int) error {
	if n == 0 || (n >= minScanIntervalS && n <= maxScanIntervalS) {
		return nil
	}
	return api.BadRequest("invalid_scan_interval",
		"scan_interval_s must be 0 (manual scans) or between %d and %d seconds", minScanIntervalS, maxScanIntervalS)
}

type patchRequest struct {
	Name          *string `json:"name"`
	ScanIntervalS *int    `json:"scan_interval_s"`
	AutoMetadata  *bool   `json:"auto_metadata"`
}

func (h *Handler) patch(w http.ResponseWriter, r *http.Request) error {
	var req patchRequest
	if err := api.DecodeJSON(w, r, &req); err != nil {
		return err
	}
	if req.Name == nil && req.ScanIntervalS == nil && req.AutoMetadata == nil {
		return api.BadRequest("empty_patch", "patch must set name, scan_interval_s or auto_metadata")
	}

	patch := catalog.LibraryPatch{AutoMetadata: req.AutoMetadata}
	if req.Name != nil {
		name := strings.TrimSpace(*req.Name)
		if name == "" || utf8.RuneCountInString(name) > maxNameLen {
			return api.BadRequest("invalid_name", "name is required and at most %d characters", maxNameLen)
		}
		patch.Name = &name
	}
	if req.ScanIntervalS != nil {
		if err := validateScanInterval(*req.ScanIntervalS); err != nil {
			return err
		}
		patch.ScanIntervalS = req.ScanIntervalS
	}

	l, err := h.store.UpdateLibrary(r.Context(), r.PathValue("id"), patch)
	if errors.Is(err, catalog.ErrNotFound) {
		return api.NotFound("library not found")
	}
	if err != nil {
		return err
	}
	counts, err := h.store.LibraryCountsFor(r.Context(), l.ID)
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, ToJSON(l, &counts))
	return nil
}
