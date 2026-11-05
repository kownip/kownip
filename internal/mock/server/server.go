// Package server is the HTTP surface of the mock moss server. It serves the
// same /api/v1 contract as the real server from in-memory fixtures, so a UI
// can be developed and debugged without a database, a library or a media
// engine behind it.
//
// It deliberately imports no feature package: the mock never touches the real
// database, catalog or playback paths.
package server

import (
	"log/slog"
	"net/http"
	"sync"
	"time"

	"github.com/kownip/moss/internal/mock/fixtures"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/jobs"
)

// SpecVersion is info.version of api/openapi.yaml, the contract this mock
// serves.
const SpecVersion = "0.33.0"

// Server is the mock HTTP handler.
type Server struct {
	state     *fixtures.State
	log       *slog.Logger
	mu        sync.RWMutex
	shortcuts shortcutStore
	startedAt time.Time
	handler   http.Handler

	// base is the fixture configuration a scenario is applied to, so a
	// runtime switch rebuilds exactly what the flags asked for.
	base     fixtures.Config
	scenario string
	view     scenarioView
	// stateSince is guarded by jobMu: live jobs older than it belong to a
	// scenario the server has left behind.
	stateSince time.Time

	// settings is the fake settings state, rebuilt when the scenario changes.
	settings mockSettings

	// prefs holds the saved preferences by key. The mock has one person, so
	// there is no per-user split; it lives for the process, not the scenario.
	prefMu sync.Mutex
	prefs  map[string]storedPreference

	// Jobs run on the real runner with fake functions, so queueing, pausing
	// and streaming behave exactly as in moss.
	runner  *jobs.Runner
	history []fixtures.Job // seeded completed jobs, replaced when the scenario changes
	jobMu   sync.RWMutex   // guards speed, scripts and history
	speed   float64
	scripts map[string]Script
}

// scenarioView is the dashboard data a scenario overrides.
type scenarioView struct {
	unavailable []string
	providers   []providerStatus
	diskFree    *int64
	diskTotal   *int64
	streams     int
}

// New builds a mock server over state. state must already be generated. log
// may be nil, which suppresses internal-error logging.
func New(state *fixtures.State, log *slog.Logger) *Server {
	s := &Server{
		state:      state,
		log:        log,
		base:       state.Config,
		startedAt:  time.Now(),
		stateSince: time.Now(),
		history:    append([]fixtures.Job(nil), state.Jobs...),
		speed:      state.Config.Speed,
		scripts:    map[string]Script{},
	}
	if s.speed <= 0 {
		s.speed = 1
	}
	sc, err := lookupScenario(state.Config.Scenario)
	if err != nil {
		sc = scenarios[0]
	}
	s.setScenarioLocked(sc)
	jobLog := log
	if jobLog == nil {
		jobLog = slog.New(slog.DiscardHandler)
	}
	s.runner = jobs.NewRunner()
	s.runner.MaxRunningPerKind = config.DefaultJobConcurrency
	s.runner.MaxLogEntries = config.DefaultJobLogEntries
	s.runner.Logger = jobLog
	// A finished scan moves the library's last_scan_at, like a real one.
	s.runner.OnFinish = func(job jobs.Job) {
		if job.Kind != "scan" || job.State != jobs.StateCompleted {
			return
		}
		s.mu.Lock()
		defer s.mu.Unlock()
		if lib := s.state.LibraryByID[job.Key]; lib != nil && !job.FinishedAt.IsZero() {
			finished := job.FinishedAt
			lib.LastScanAt = &finished
		}
	}
	mux := api.NewMux()
	s.Routes(mux)
	s.handler = mux
	return s
}

// Close stops every queued and running job. It is safe to call more than
// once but not concurrently with itself.
func (s *Server) Close() { s.runner.Close() }

// Routes registers every mock route on r. Features share one router so a test
// can pin the whole surface.
func (s *Server) Routes(r api.Router) {
	r.Handle("GET /healthz", api.Handle(s.health, s.log))
	r.Handle("GET /api/v1/server", api.Handle(s.serverInfo, s.log))
	r.Handle("GET /openapi.yaml", s.specDocument("application/yaml; charset=utf-8", specYAML))
	r.Handle("GET /openapi.json", s.specDocument("application/json; charset=utf-8", specJSON))
	r.Handle("GET /metrics", http.HandlerFunc(s.metrics))
	r.Handle("GET /api/v1/admin/dashboard", api.Handle(s.dashboard, s.log))
	r.Handle("GET /api/v1/admin/config", api.Handle(s.getConfig, s.log))
	r.Handle("GET /api/v1/admin/metrics", api.Handle(s.metricsHistory, s.log))
	r.Handle("GET /api/v1/admin/streams", api.Handle(s.getStreams, s.log))
	r.Handle("GET /api/v1/admin/fs", api.Handle(s.listDirectories, s.log))
	r.Handle("GET /api/v1/libraries/import/preview", api.Handle(s.previewLibraryImport, s.log))
	r.Handle("POST /api/v1/libraries/import", api.Handle(s.importLibraries, s.log))
	r.Handle("PATCH /api/v1/admin/config", api.Handle(s.patchConfig, s.log))

	r.Handle("GET /api/v1/libraries", api.Handle(s.listLibraries, s.log))
	r.Handle("POST /api/v1/libraries", api.Handle(s.createLibrary, s.log))
	r.Handle("GET /api/v1/libraries/{id}", api.Handle(s.getLibrary, s.log))
	r.Handle("PATCH /api/v1/libraries/{id}", api.Handle(s.patchLibrary, s.log))
	r.Handle("DELETE /api/v1/libraries/{id}", api.Handle(s.deleteLibrary, s.log))
	r.Handle("POST /api/v1/libraries/{id}/scan", api.Handle(s.startScan, s.log))
	r.Handle("GET /api/v1/libraries/{id}/scan", api.Handle(s.latestScan, s.log))
	r.Handle("POST /api/v1/libraries/{id}/metadata/refresh", api.Handle(s.startMetadataRefresh, s.log))
	r.Handle("GET /api/v1/libraries/{id}/metadata/refresh", api.Handle(s.latestMetadataRefresh, s.log))

	// The real runner serves job logs (JSON and SSE) and control; listing and
	// lookup merge in the seeded completed history.
	jobRoutes := api.NewMux()
	s.runner.Routes(jobRoutes)
	r.Handle("GET /api/v1/jobs", api.Handle(s.listJobs, s.log))
	r.Handle("GET /api/v1/jobs/{id}", api.Handle(s.getJob, s.log))
	r.Handle("GET /api/v1/jobs/{id}/logs", jobRoutes)
	r.Handle("POST /api/v1/jobs/{id}/cancel", s.jobControl("cancel", jobRoutes))
	r.Handle("POST /api/v1/jobs/{id}/pause", s.jobControl("pause", jobRoutes))
	r.Handle("POST /api/v1/jobs/{id}/resume", s.jobControl("resume", jobRoutes))
	r.Handle("GET /api/v1/activity", api.Handle(s.listActivity, s.log))

	r.Handle("GET /api/v1/titles", api.Handle(s.listAllTitles, s.log))
	r.Handle("GET /api/v1/rows", api.Handle(s.listRows, s.log))
	r.Handle("GET /api/v1/rows/{id}", api.Handle(s.getRow, s.log))
	r.Handle("GET /api/v1/me/shortcuts", api.Handle(s.listShortcuts, s.log))
	r.Handle("POST /api/v1/me/shortcuts", api.Handle(s.createShortcut, s.log))
	r.Handle("PATCH /api/v1/me/shortcuts/{id}", api.Handle(s.patchShortcut, s.log))
	r.Handle("DELETE /api/v1/me/shortcuts/{id}", api.Handle(s.deleteShortcut, s.log))
	r.Handle("GET /api/v1/libraries/{id}/titles", api.Handle(s.listTitles, s.log))
	r.Handle("GET /api/v1/movies/{id}", api.Handle(s.getMovie, s.log))
	r.Handle("GET /api/v1/libraries/{id}/collections", api.Handle(s.listLibraryCollections, s.log))
	r.Handle("GET /api/v1/collections", api.Handle(s.listAllCollections, s.log))
	r.Handle("GET /api/v1/collections/{id}", api.Handle(s.getCollection, s.log))
	r.Handle("GET /api/v1/series/{id}", api.Handle(s.getSeries, s.log))
	r.Handle("GET /api/v1/series/{id}/progress", api.Handle(s.getSeriesProgress, s.log))
	r.Handle("GET /api/v1/seasons/{id}/episodes", api.Handle(s.listEpisodes, s.log))
	r.Handle("GET /api/v1/episodes/{id}", api.Handle(s.getEpisode, s.log))
	r.Handle("GET /api/v1/search", api.Handle(s.search, s.log))
	r.Handle("POST /api/v1/admin/search/reindex", api.Handle(s.reindexSearch, s.log))
	r.Handle("GET /api/v1/search/online", api.Handle(s.searchOnline, s.log))
	r.Handle("GET /api/v1/metadata/{id}", api.Handle(s.getTitleMetadata, s.log))
	r.Handle("GET /api/v1/me/settings", api.Handle(s.listUserSettings, s.log))
	r.Handle("GET /api/v1/admin/search", s.adminSearch())

	r.Handle("GET /images/movies/{id}/poster", api.Handle(s.movieImage("poster"), s.log))
	r.Handle("GET /images/movies/{id}/backdrop", api.Handle(s.movieImage("backdrop"), s.log))
	r.Handle("GET /images/series/{id}/poster", api.Handle(s.seriesImage("poster"), s.log))
	r.Handle("GET /images/series/{id}/backdrop", api.Handle(s.seriesImage("backdrop"), s.log))
	r.Handle("GET /images/seasons/{id}/poster", api.Handle(s.seasonImage, s.log))
	r.Handle("GET /images/episodes/{id}/thumb", api.Handle(s.episodeImage, s.log))

	r.Handle("POST /api/v1/items/{id}/playback", api.Handle(s.startPlayback, s.log))
	r.Handle("GET /api/v1/items/{id}/progress", api.Handle(s.getProgress, s.log))
	r.Handle("PUT /api/v1/items/{id}/progress", api.Handle(s.putProgress, s.log))
	r.Handle("DELETE /api/v1/items/{id}/progress", api.Handle(s.deleteProgress, s.log))
	r.Handle("GET /api/v1/continue-watching", api.Handle(s.listContinueWatching, s.log))
	r.Handle("GET /api/v1/me/preferences/{key}", api.Handle(s.getPreference, s.log))
	r.Handle("PUT /api/v1/me/preferences/{key}", api.Handle(s.putPreference, s.log))
	r.Handle("DELETE /api/v1/me/preferences/{key}", api.Handle(s.deletePreference, s.log))
	r.Handle("POST /api/v1/auth/login", api.Handle(s.login, s.log))
	r.Handle("POST /api/v1/auth/logout", api.Handle(s.logout, s.log))
	r.Handle("GET /api/v1/auth/me", api.Handle(s.me, s.log))
	r.Handle("POST /api/v1/auth/password", api.Handle(s.changePassword, s.log))
	r.Handle("GET /api/v1/admin/users", api.Handle(s.listUsers, s.log))
	r.Handle("POST /api/v1/admin/users", api.Handle(s.createUser, s.log))
	r.Handle("GET /api/v1/admin/users/{id}", api.Handle(s.getUser, s.log))
	r.Handle("PATCH /api/v1/admin/users/{id}", api.Handle(s.patchUser, s.log))
	r.Handle("GET /api/v1/admin/roles", api.Handle(s.listRoles, s.log))
	r.Handle("POST /api/v1/admin/roles", api.Handle(s.createRole, s.log))
	r.Handle("PATCH /api/v1/admin/roles/{id}", api.Handle(s.renameRole, s.log))
	r.Handle("DELETE /api/v1/admin/roles/{id}", api.Handle(s.deleteRole, s.log))
	r.Handle("GET /api/v1/admin/users/{id}/roles", api.Handle(s.getUserRoles, s.log))
	r.Handle("PUT /api/v1/admin/users/{id}/roles", api.Handle(s.putUserRoles, s.log))
	r.Handle("GET /api/v1/admin/libraries/{id}/access", api.Handle(s.getLibraryAccess, s.log))
	r.Handle("PUT /api/v1/admin/libraries/{id}/access", api.Handle(s.putLibraryAccess, s.log))
	r.Handle("GET /api/v1/auth/setup", api.Handle(s.setupState, s.log))
	r.Handle("POST /api/v1/auth/setup", api.Handle(s.setup, s.log))

	r.Handle("GET /video/{token}/{path...}", api.Handle(s.media, s.log))

	// Mock-only controls, outside /api/v1 and the reserved prefixes.
	r.Handle("GET /__mock/", api.Handle(s.controlPage, s.log))
	r.Handle("POST /__mock/scenario", api.Handle(s.setScenarioControl, s.log))
	r.Handle("POST /__mock/speed", api.Handle(s.setSpeedControl, s.log))
	r.Handle("POST /__mock/reset", api.Handle(s.resetControl, s.log))
	r.Handle("POST /__mock/jobs", api.Handle(s.startControlJob, s.log))

	// Anything else under /api/ is a JSON 404, never an HTML page.
	r.Handle("/api/", api.Handle(func(http.ResponseWriter, *http.Request) error {
		return api.NotFound("no such endpoint")
	}, s.log))
}

func (s *Server) ServeHTTP(w http.ResponseWriter, r *http.Request) { s.handler.ServeHTTP(w, r) }

// Routes returns the registered patterns, sorted, for tests and debugging.
func (s *Server) Mux() *api.Mux { return s.handler.(*api.Mux) }

func (s *Server) health(w http.ResponseWriter, _ *http.Request) error {
	api.WriteJSON(w, http.StatusOK, map[string]string{"status": "ok"})
	return nil
}

// serverInfo mirrors GET /api/v1/server. The mock has no MOSS_SERVER_NAME, so
// the name is empty, as the mock dashboard reports it.
func (s *Server) serverInfo(w http.ResponseWriter, _ *http.Request) error {
	api.WriteJSON(w, http.StatusOK, map[string]string{"name": "", "version": "mock", "spec_version": SpecVersion})
	return nil
}

func (s *Server) metrics(w http.ResponseWriter, _ *http.Request) {
	w.Header().Set("Content-Type", "text/plain; version=0.0.4")
	_, _ = w.Write([]byte(`# HELP moss_http_requests_in_flight HTTP requests being served.
# TYPE moss_http_requests_in_flight gauge
moss_http_requests_in_flight 1
# HELP moss_mock Fixture marker; always 1.
# TYPE moss_mock gauge
moss_mock 1
`))
}
