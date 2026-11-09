package jobsapi

import (
	"errors"
	"net/http"
	"sort"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/scan"
	"github.com/kownip/moss/internal/platform/api"
)

// FileJSON is a file that has not been probed: waiting for its probe, or
// failed.
type FileJSON struct {
	ID       string    `json:"id"`
	Path     string    `json:"path"`
	Size     int64     `json:"size_bytes"`
	State    string    `json:"state"` // "unprobed" or "failed"
	Error    string    `json:"error,omitempty"`
	TaskID   string    `json:"task_id,omitempty"`
	Attempts int       `json:"attempts,omitempty"`
	FailedAt time.Time `json:"failed_at,omitzero"`
}

func failedFile(f catalog.VideoFile, p scan.FailedProbe) FileJSON {
	return FileJSON{ID: f.ID, Path: f.RelPath, Size: f.Size, State: "failed",
		Error: p.Error, TaskID: p.TaskID, Attempts: p.Attempts, FailedAt: p.At}
}

// libraryFiles lists a library's files that have no probe result: state
// unprobed (the default) lists every such file, marking those whose probe
// failed; state failed lists only the failures. Paged by path with after.
func (h *Handler) libraryFiles(w http.ResponseWriter, r *http.Request) error {
	q := r.URL.Query()
	state := q.Get("state")
	if state == "" {
		state = "unprobed"
	}
	if state != "unprobed" && state != "failed" {
		return api.BadRequest("invalid_state", "state must be unprobed or failed")
	}
	limit, err := parseLimit(q, 100, 500)
	if err != nil {
		return err
	}
	after := q.Get("after")
	id := r.PathValue("id")
	if _, err := h.libraries.GetLibrary(r.Context(), id); errors.Is(err, catalog.ErrNotFound) {
		return api.NotFound("library not found")
	} else if err != nil {
		return err
	}
	probes, err := scan.FailedProbes(r.Context(), h.sched.Store())
	if err != nil {
		return err
	}
	out := struct {
		Items     []FileJSON `json:"items"`
		Total     int        `json:"total"`
		NextAfter string     `json:"next_after,omitempty"`
	}{Items: []FileJSON{}}

	if state == "unprobed" {
		files, total, err := h.libraries.UnprobedFiles(r.Context(), id, after, limit)
		if err != nil {
			return err
		}
		out.Total = total
		for _, f := range files {
			item := FileJSON{ID: f.ID, Path: f.RelPath, Size: f.Size, State: "unprobed"}
			if p, ok := probes[f.ID]; ok && p.Version == f.Version {
				item = failedFile(f, p)
			}
			out.Items = append(out.Items, item)
		}
		if len(files) == limit && len(files) < total {
			out.NextAfter = files[len(files)-1].RelPath
		}
		api.WriteJSON(w, http.StatusOK, out)
		return nil
	}

	var failed []FileJSON
	for fileID, p := range probes {
		f, err := h.libraries.GetVideoFile(r.Context(), fileID)
		if errors.Is(err, catalog.ErrNotFound) {
			continue
		}
		if err != nil {
			return err
		}
		if f.LibraryID != id || f.Removed() || !f.ProbedAt.IsZero() || p.Version != f.Version {
			continue
		}
		failed = append(failed, failedFile(f, p))
	}
	sort.Slice(failed, func(i, j int) bool { return failed[i].Path < failed[j].Path })
	out.Total = len(failed)
	for _, f := range failed {
		if f.Path <= after {
			continue
		}
		if len(out.Items) == limit {
			out.NextAfter = out.Items[len(out.Items)-1].Path
			break
		}
		out.Items = append(out.Items, f)
	}
	api.WriteJSON(w, http.StatusOK, out)
	return nil
}
