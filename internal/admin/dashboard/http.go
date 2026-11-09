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
	libapi "github.com/kownip/moss/internal/catalog/libraries"
	"github.com/kownip/moss/internal/platform/api"
)

const (
	defaultCount = 10
	maxCount     = 50
	pingTimeout  = 2 * time.Second
)

// Section names reported in "unavailable".
const (
	sectionLibraries         = "libraries"
	sectionLibraryCounts     = "library_counts"
	sectionResources         = "resources"
	sectionMetadataProviders = "metadata_providers"
	sectionStreams           = "streams"
	sectionJobs              = "jobs"
	sectionActivity          = "activity"
)

// ServerInfo describes the running binary.
type ServerInfo struct {
	// Name is the server name from MOSS_SERVER_NAME; empty for none.
	Name string
	// Version is the moss build version.
	Version string
	// SpecVersion is info.version of the API spec this build serves.
	SpecVersion string
	// StartedAt is when the server was built, not the time of a request.
	StartedAt time.Time
}

// MetadataProvider is one metadata source in the dashboard. Outcomes are not
// tracked per provider, so last success and last error are not reported.
type MetadataProvider struct {
	Name       string
	Configured bool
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
	// Jobs counts the jobs by state and lists up to recent of them, newest
	// first, from the task scheduler. Nil omits the section.
	Jobs func(ctx context.Context, recent int) (JobsSummary, error)
	// Activity returns up to limit recent events, newest first, and the
	// number of events that fell out of the ring. Each event is marshalled as is.
	Activity func(limit int) (events []any, dropped int64)
	// Resources returns process memory, data-directory space and the library
	// roots. Nil leaves the section out. A part that cannot be built inside a
	// successful result is omitted by the Source, not by this handler.
	Resources func(ctx context.Context) (Resources, error)
	// MetadataProviders lists the metadata sources this build knows. Nil
	// leaves the section out.
	MetadataProviders func() ([]MetadataProvider, error)
	// Streams returns the streams section, the body GET /api/v1/admin/streams
	// serves. Each value is marshalled as is. Nil leaves the section out.
	Streams func() (any, error)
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
type libraryJSON = libapi.LibraryJSON

// JobsSummary is the dashboard's view of the scheduler's jobs. Recent holds
// the jobs as the jobs endpoint renders them, so both stay in step.
type JobsSummary struct {
	Running, Paused, Queued int
	Recent                  []any
}

type jobsJSON struct {
	Running int   `json:"running"`
	Paused  int   `json:"paused"`
	Queued  int   `json:"queued"`
	Recent  []any `json:"recent"`
}

type libraryCountJSON struct {
	LibraryID string `json:"library_id"`
	Movies    int    `json:"movies"`
	Series    int    `json:"series"`
	Seasons   int    `json:"seasons"`
	Episodes  int    `json:"episodes"`
	Files     int    `json:"files"`
	Unprobed  int    `json:"unprobed"`
	Unmatched int    `json:"unmatched"`
	SizeBytes int64  `json:"size_bytes"`
}

type serverJSON struct {
	Name        string    `json:"name"`
	Version     string    `json:"version"`
	SpecVersion string    `json:"spec_version"`
	UptimeS     int64     `json:"uptime_s"`
	StartedAt   time.Time `json:"started_at"`
}

type activityJSON struct {
	Dropped int64 `json:"dropped"`
	Recent  []any `json:"recent"`
}

// memoryJSON is the process part of the resources section.
type memoryJSON struct {
	AllocBytes uint64 `json:"alloc_bytes"`
	SysBytes   uint64 `json:"sys_bytes"`
}

// dataDirJSON is the filesystem part of the resources section.
type dataDirJSON struct {
	FreeBytes  int64 `json:"free_bytes"`
	TotalBytes int64 `json:"total_bytes"`
}

type libraryRootJSON struct {
	LibraryID string `json:"library_id"`
	Readable  bool   `json:"readable"`
}

// resourcesJSON omits a sub-part that could not be built; the rest stays.
type resourcesJSON struct {
	Memory       *memoryJSON        `json:"memory,omitempty"`
	DataDir      *dataDirJSON       `json:"data_dir,omitempty"`
	LibraryRoots *[]libraryRootJSON `json:"library_roots,omitempty"`
}

// metadataProviderJSON never carries last_success_at or last_error: moss does
// not track outcomes per provider, so the two optional spec fields stay unset.
type metadataProviderJSON struct {
	Name       string `json:"name"`
	Configured bool   `json:"configured"`
}

// response leaves out a section that could not be built; its name is then in
// Unavailable.
type response struct {
	GeneratedAt       time.Time               `json:"generated_at"`
	Unavailable       []string                `json:"unavailable"`
	Health            healthJSON              `json:"health"`
	Server            *serverJSON             `json:"server,omitempty"`
	Libraries         *[]libraryJSON          `json:"libraries,omitempty"`
	LibraryCounts     *[]libraryCountJSON     `json:"library_counts,omitempty"`
	Jobs              *jobsJSON               `json:"jobs,omitempty"`
	Activity          *activityJSON           `json:"activity,omitempty"`
	Resources         *resourcesJSON          `json:"resources,omitempty"`
	MetadataProviders *[]metadataProviderJSON `json:"metadata_providers,omitempty"`
	Streams           any                     `json:"streams,omitempty"`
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
			Name:        info.Name,
			Version:     info.Version,
			SpecVersion: info.SpecVersion,
			UptimeS:     uptime,
			StartedAt:   info.StartedAt.UTC(),
		}
	}

	countsByID := map[string]catalog.LibraryCounts{}
	if h.src.LibraryCounts != nil {
		counts, err := h.src.LibraryCounts(r.Context())
		if err != nil {
			h.warn("dashboard: library counts", "error", err)
			resp.Unavailable = append(resp.Unavailable, sectionLibraryCounts)
		} else {
			items := make([]libraryCountJSON, 0, len(counts))
			for _, c := range counts {
				countsByID[c.LibraryID] = c
				items = append(items, libraryCountJSON{
					LibraryID: c.LibraryID, Movies: c.Movies, Series: c.Series,
					Seasons: c.Seasons, Episodes: c.Episodes, Files: c.Files,
					Unprobed: c.Unprobed, Unmatched: c.Unmatched, SizeBytes: c.SizeBytes,
				})
			}
			resp.LibraryCounts = &items
		}
	}

	libs, err := h.src.Libraries(r.Context())
	if err != nil {
		h.warn("dashboard: list libraries", "error", err)
		resp.Unavailable = append(resp.Unavailable, sectionLibraries)
	} else {
		items := make([]libraryJSON, 0, len(libs))
		for _, l := range libs {
			var c *catalog.LibraryCounts
			if got, ok := countsByID[l.ID]; ok {
				c = &got
			}
			items = append(items, libapi.ToJSON(l, c))
		}
		resp.Libraries = &items
	}

	if h.src.Jobs != nil {
		sum, err := h.src.Jobs(r.Context(), jobCount)
		if err != nil {
			h.warn("dashboard: jobs", "error", err)
			resp.Unavailable = append(resp.Unavailable, sectionJobs)
		} else {
			recent := sum.Recent
			if recent == nil {
				recent = []any{}
			}
			resp.Jobs = &jobsJSON{Running: sum.Running, Paused: sum.Paused, Queued: sum.Queued, Recent: recent}
		}
	}

	events, dropped := h.src.Activity(activityCount)
	if events == nil {
		events = []any{}
	}
	resp.Activity = &activityJSON{Dropped: dropped, Recent: events}

	if h.src.Resources != nil {
		res, err := h.src.Resources(r.Context())
		if err != nil {
			h.warn("dashboard: resources", "error", err)
			resp.Unavailable = append(resp.Unavailable, sectionResources)
		} else {
			resp.Resources = toResourcesJSON(res)
		}
	}

	if h.src.MetadataProviders != nil {
		providers, err := h.src.MetadataProviders()
		if err != nil {
			h.warn("dashboard: metadata providers", "error", err)
			resp.Unavailable = append(resp.Unavailable, sectionMetadataProviders)
		} else {
			items := make([]metadataProviderJSON, 0, len(providers))
			for _, p := range providers {
				items = append(items, metadataProviderJSON{Name: p.Name, Configured: p.Configured})
			}
			resp.MetadataProviders = &items
		}
	}

	if h.src.Streams != nil {
		s, err := h.src.Streams()
		if err != nil {
			h.warn("dashboard: streams", "error", err)
			resp.Unavailable = append(resp.Unavailable, sectionStreams)
		} else {
			resp.Streams = s
		}
	}

	api.WriteJSON(w, http.StatusOK, resp)
	return nil
}

func toResourcesJSON(res Resources) *resourcesJSON {
	out := &resourcesJSON{}
	if res.Memory != nil {
		out.Memory = &memoryJSON{AllocBytes: res.Memory.AllocBytes, SysBytes: res.Memory.SysBytes}
	}
	if res.DataDir != nil {
		out.DataDir = &dataDirJSON{FreeBytes: res.DataDir.FreeBytes, TotalBytes: res.DataDir.TotalBytes}
	}
	if res.LibraryRoots != nil {
		roots := make([]libraryRootJSON, 0, len(res.LibraryRoots))
		for _, root := range res.LibraryRoots {
			roots = append(roots, libraryRootJSON{LibraryID: root.LibraryID, Readable: root.Readable})
		}
		out.LibraryRoots = &roots
	}
	return out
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
