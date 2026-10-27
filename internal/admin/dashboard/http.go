// Package dashboard serves the aggregated admin dashboard: health, libraries,
// jobs and recent media activity in one response, so an admin tool does not
// stitch several calls together. Every part comes from a small interface
// defined here; internal/server wires the real sources.
package dashboard

import (
	"context"
	"log/slog"
	"net/http"
	"net/url"
	"strconv"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/jobs"
)

const (
	defaultCount = 10
	maxCount     = 50
	pingTimeout  = 2 * time.Second
)

// Section names reported in "unavailable".
const (
	sectionLibraries     = "libraries"
	sectionLibraryCounts = "library_counts"
	sectionJobs          = "jobs"
	sectionActivity      = "activity"
)

// ServerInfo describes the running binary.
type ServerInfo struct {
	// Version is the moss build version.
	Version string
	// SpecVersion is info.version of the API spec this build serves.
	SpecVersion string
	// StartedAt is when the server was built, not the time of a request.
	StartedAt time.Time
}

// Sources is everything the dashboard reads.
type Sources struct {
	// Ping reports whether the database answers.
	Ping func(ctx context.Context) error
	// Libraries lists every library.
	Libraries func(ctx context.Context) ([]catalog.Library, error)
	// LibraryCounts returns item counts per library, in ListLibraries order.
	LibraryCounts func(ctx context.Context) ([]catalog.LibraryCounts, error)
	// Server reports the build and start time shown in the server section.
	Server func() ServerInfo
	// Jobs lists jobs, newest first.
	Jobs func() []jobs.Job
	// Activity returns up to limit recent events, newest first, and the
	// number of events that fell out of the ring. Each event is marshalled as is.
	Activity func(limit int) (events []any, dropped int64)
}

// Handler serves GET /api/v1/admin/dashboard.
type Handler struct {
	src Sources
	log *slog.Logger
	now func() time.Time
}

// New builds the handler. log may be nil.
func New(src Sources, log *slog.Logger) *Handler {
	return &Handler{src: src, log: log, now: time.Now}
}

func (h *Handler) Routes(r api.Router) {
	r.Handle("GET /api/v1/admin/dashboard", api.Handle(h.get, h.log))
}

type healthJSON struct {
	Status string `json:"status"`
}

// libraryJSON has the wire shape of the libraries endpoint.
type libraryJSON struct {
	ID            string    `json:"id"`
	Name          string    `json:"name"`
	Kind          string    `json:"kind"`
	StorageType   string    `json:"storage_type"`
	RootPath      string    `json:"root_path"`
	ScanIntervalS int       `json:"scan_interval_s"`
	LastScanAt    time.Time `json:"last_scan_at,omitzero"`
	CreatedAt     time.Time `json:"created_at"`
}

type jobsJSON struct {
	Running int        `json:"running"`
	Recent  []jobs.Job `json:"recent"`
}

type libraryCountJSON struct {
	LibraryID string `json:"library_id"`
	Movies    int    `json:"movies"`
	Series    int    `json:"series"`
	Episodes  int    `json:"episodes"`
	Files     int    `json:"files"`
	Unprobed  int    `json:"unprobed"`
	Unmatched int    `json:"unmatched"`
}

type serverJSON struct {
	Version     string    `json:"version"`
	SpecVersion string    `json:"spec_version"`
	UptimeS     int64     `json:"uptime_s"`
	StartedAt   time.Time `json:"started_at"`
}

type activityJSON struct {
	Dropped int64 `json:"dropped"`
	Recent  []any `json:"recent"`
}

// response leaves out a section that could not be built; its name is then in
// Unavailable.
type response struct {
	GeneratedAt   time.Time           `json:"generated_at"`
	Unavailable   []string            `json:"unavailable"`
	Health        healthJSON          `json:"health"`
	Server        *serverJSON         `json:"server,omitempty"`
	Libraries     *[]libraryJSON      `json:"libraries,omitempty"`
	LibraryCounts *[]libraryCountJSON `json:"library_counts,omitempty"`
	Jobs          *jobsJSON           `json:"jobs,omitempty"`
	Activity      *activityJSON       `json:"activity,omitempty"`
}

func (h *Handler) get(w http.ResponseWriter, r *http.Request) error {
	query, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	jobCount, err := parseCount(query, "jobs")
	if err != nil {
		return err
	}
	activityCount, err := parseCount(query, "activity")
	if err != nil {
		return err
	}

	resp := response{GeneratedAt: h.now().UTC(), Unavailable: []string{}, Health: healthJSON{Status: "ok"}}

	ctx, cancel := context.WithTimeout(r.Context(), pingTimeout)
	defer cancel()
	if err := h.src.Ping(ctx); err != nil {
		h.warn("dashboard: database ping", "error", err)
		resp.Health.Status = "unhealthy"
	}

	if h.src.Server != nil {
		info := h.src.Server()
		uptime := int64(h.now().Sub(info.StartedAt) / time.Second)
		if uptime < 0 {
			uptime = 0
		}
		resp.Server = &serverJSON{
			Version:     info.Version,
			SpecVersion: info.SpecVersion,
			UptimeS:     uptime,
			StartedAt:   info.StartedAt.UTC(),
		}
	}

	libs, err := h.src.Libraries(r.Context())
	if err != nil {
		h.warn("dashboard: list libraries", "error", err)
		resp.Unavailable = append(resp.Unavailable, sectionLibraries)
	} else {
		items := make([]libraryJSON, 0, len(libs))
		for _, l := range libs {
			items = append(items, libraryJSON{
				ID: l.ID, Name: l.Name, Kind: l.Kind, StorageType: l.StorageType, RootPath: l.RootPath,
				ScanIntervalS: l.ScanIntervalS, LastScanAt: l.LastScanAt, CreatedAt: l.CreatedAt,
			})
		}
		resp.Libraries = &items
	}

	if h.src.LibraryCounts != nil {
		counts, err := h.src.LibraryCounts(r.Context())
		if err != nil {
			h.warn("dashboard: library counts", "error", err)
			resp.Unavailable = append(resp.Unavailable, sectionLibraryCounts)
		} else {
			items := make([]libraryCountJSON, 0, len(counts))
			for _, c := range counts {
				items = append(items, libraryCountJSON{
					LibraryID: c.LibraryID, Movies: c.Movies, Series: c.Series,
					Episodes: c.Episodes, Files: c.Files, Unprobed: c.Unprobed,
					Unmatched: c.Unmatched,
				})
			}
			resp.LibraryCounts = &items
		}
	}

	all := h.src.Jobs()
	running := 0
	for _, j := range all {
		if j.State == jobs.StateRunning {
			running++
		}
	}
	recent := all
	if len(recent) > jobCount {
		recent = recent[:jobCount]
	}
	resp.Jobs = &jobsJSON{Running: running, Recent: append([]jobs.Job{}, recent...)}

	events, dropped := h.src.Activity(activityCount)
	if events == nil {
		events = []any{}
	}
	resp.Activity = &activityJSON{Dropped: dropped, Recent: events}

	api.WriteJSON(w, http.StatusOK, resp)
	return nil
}

func (h *Handler) warn(msg string, args ...any) {
	if h.log != nil {
		h.log.Warn(msg, args...)
	}
}

func parseCount(q url.Values, name string) (int, error) {
	raw := q.Get(name)
	if raw == "" {
		return defaultCount, nil
	}
	n, err := strconv.Atoi(raw)
	if err != nil || n < 0 || n > maxCount {
		return 0, api.BadRequest("invalid_limit", "%s must be between 0 and %d", name, maxCount)
	}
	return n, nil
}
