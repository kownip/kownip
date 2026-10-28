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
)

// SpecVersion is info.version of api/openapi.yaml, the contract this mock
// serves.
const SpecVersion = "0.14.0"

// Server is the mock HTTP handler.
type Server struct {
	state     *fixtures.State
	log       *slog.Logger
	mu        sync.RWMutex
	startedAt time.Time
	handler   http.Handler
}

// New builds a mock server over state. state must already be generated. log
// may be nil, which suppresses internal-error logging.
func New(state *fixtures.State, log *slog.Logger) *Server {
	s := &Server{state: state, log: log, startedAt: time.Now()}
	mux := api.NewMux()
	s.Routes(mux)
	s.handler = mux
	return s
}

// Routes registers every mock route on r. Features share one router so a test
// can pin the whole surface.
func (s *Server) Routes(r api.Router) {
	r.Handle("GET /healthz", api.Handle(s.health, s.log))
	r.Handle("GET /metrics", http.HandlerFunc(s.metrics))
	r.Handle("GET /api/v1/admin/dashboard", api.Handle(s.dashboard, s.log))

	r.Handle("GET /api/v1/libraries", api.Handle(s.listLibraries, s.log))
	r.Handle("POST /api/v1/libraries", api.Handle(s.createLibrary, s.log))
	r.Handle("GET /api/v1/libraries/{id}", api.Handle(s.getLibrary, s.log))
	r.Handle("PATCH /api/v1/libraries/{id}", api.Handle(s.patchLibrary, s.log))
	r.Handle("DELETE /api/v1/libraries/{id}", api.Handle(s.deleteLibrary, s.log))
	r.Handle("POST /api/v1/libraries/{id}/scan", api.Handle(s.startScan, s.log))
	r.Handle("GET /api/v1/libraries/{id}/scan", api.Handle(s.latestScan, s.log))
	r.Handle("POST /api/v1/libraries/{id}/metadata/refresh", api.Handle(s.startMetadataRefresh, s.log))
	r.Handle("GET /api/v1/libraries/{id}/metadata/refresh", api.Handle(s.latestMetadataRefresh, s.log))

	r.Handle("GET /api/v1/jobs", api.Handle(s.listJobs, s.log))
	r.Handle("GET /api/v1/jobs/{id}", api.Handle(s.getJob, s.log))
	r.Handle("POST /api/v1/jobs/{id}/cancel", api.Handle(s.cancelJob, s.log))
	r.Handle("POST /api/v1/jobs/{id}/pause", api.Handle(s.pauseJob, s.log))
	r.Handle("POST /api/v1/jobs/{id}/resume", api.Handle(s.resumeJob, s.log))
	r.Handle("GET /api/v1/jobs/{id}/logs", api.Handle(s.getJobLogs, s.log))
	r.Handle("GET /api/v1/activity", api.Handle(s.listActivity, s.log))

	r.Handle("GET /api/v1/libraries/{id}/movies", api.Handle(s.listMovies, s.log))
	r.Handle("GET /api/v1/movies/{id}", api.Handle(s.getMovie, s.log))
	r.Handle("GET /api/v1/libraries/{id}/series", api.Handle(s.listSeries, s.log))
	r.Handle("GET /api/v1/series/{id}", api.Handle(s.getSeries, s.log))
	r.Handle("GET /api/v1/seasons/{id}/episodes", api.Handle(s.listEpisodes, s.log))
	r.Handle("GET /api/v1/episodes/{id}", api.Handle(s.getEpisode, s.log))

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

	r.Handle("GET /video/{token}/{path...}", api.Handle(s.media, s.log))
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
