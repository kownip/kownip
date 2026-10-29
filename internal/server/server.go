// Package server is the HTTP surface of moss. It mounts every feature's routes
// in one place so the full route list can be pinned by a test.
//
// Reserved prefixes: /api/ answers JSON only, /video/ is vod's media handler,
// /images/ serves movie artwork, /healthz is the health check, /metrics is the
// Prometheus scrape endpoint. Anything else is left for the web UI.
package server

import (
	"context"
	"log/slog"
	"net/http"
	"runtime/debug"
	"strings"
	"time"

	"github.com/kownip/moss/internal/accounts/auth"
	"github.com/kownip/moss/internal/admin/dashboard"
	"github.com/kownip/moss/internal/admin/fs"
	"github.com/kownip/moss/internal/admin/metricshistory"
	"github.com/kownip/moss/internal/admin/settings"
	"github.com/kownip/moss/internal/admin/streams"
	"github.com/kownip/moss/internal/app"
	"github.com/kownip/moss/internal/catalog/browse"
	"github.com/kownip/moss/internal/catalog/libraries"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/playback/progress"
	"github.com/kownip/moss/internal/playback/start"
)

// Server is the http.Handler for a running App.
type Server struct {
	mux     *api.Mux
	handler http.Handler
}

// SpecVersion is info.version of api/openapi.yaml, the contract this binary
// serves. openapi_test.go fails when the two drift apart.
const SpecVersion = "0.25.0"

func New(a *app.App) *Server {
	log := a.Logger
	mux := api.NewMux()

	mux.Handle("GET /healthz", api.Handle(health(a), log))
	mux.Handle("GET /metrics", a.Metrics.Handler())
	libraries.New(a.Store, log).WithDelete(a, a.Engine, a.Config.DataDir).Routes(mux)
	browse.New(a.Store, a.Config.DataDir, log).Routes(mux)
	a.Scans.Routes(mux)
	a.Metadata.Routes(mux)
	a.Jobs.Routes(mux)
	start.New(start.CatalogItems(a.Store), a.Engine, a.Signer, a.PlaybackLinkTTL(), log,
		start.WithProgress(progress.NewResumeLookup(a.Progress, log)),
		start.WithAdmission(a.TranscodeLimit),
		start.WithTTLProvider(a.PlaybackLinkTTL),
		start.WithSessions(startSessions{a.Sessions})).Routes(mux)
	progress.New(a.Progress, progress.CatalogItems(a.Store), log).Routes(mux)
	a.Activity.Routes(mux)
	settings.New(a.Settings, log).Routes(adminRouter{mux})
	metricshistory.New(a.History, log).Routes(adminRouter{mux})
	fs.New(log).Routes(adminRouter{mux})
	streamsSection := streams.New(sessionViews{a.Sessions}, log,
		streams.WithPositions(progressPositions{store: a.Progress, log: log}))
	streamsSection.Routes(adminRouter{mux})
	dashboard.New(dashboard.Sources{
		Ping:          a.DB.PingContext,
		Libraries:     a.Store.ListLibraries,
		LibraryCounts: a.Store.LibraryCounts,
		Server: func() dashboard.ServerInfo {
			return dashboard.ServerInfo{
				Version:     app.BuildVersion(),
				SpecVersion: SpecVersion,
				StartedAt:   a.StartedAt,
			}
		},
		Jobs: a.Jobs.List,
		Activity: func(limit int) ([]any, int64) {
			events, dropped := a.Activity.Recent(limit)
			out := make([]any, len(events))
			for i, e := range events {
				out[i] = e
			}
			return out, dropped
		},
		Resources: dashboard.ResourcesSource(a.Config.DataDir, a.Store.ListLibraries),
		MetadataProviders: func() ([]dashboard.MetadataProvider, error) {
			providers := make([]dashboard.MetadataProvider, 0, len(a.MetadataProviders))
			for _, p := range a.MetadataProviders {
				providers = append(providers, dashboard.MetadataProvider{Name: p.Name, Configured: p.Configured})
			}
			return providers, nil
		},
		Streams: func() (any, error) {
			return streamsSection.Body(time.Now()), nil
		},
	}, log).Routes(mux)

	authService := auth.New(a.Users, auth.Config{
		TTL: a.Config.AuthSessionTTL, MaxAge: a.Config.AuthSessionMaxAge, CookieSecure: a.Config.CookieSecure,
		SetupCode: a.Config.SetupCode.Reveal(),
	}, log)
	if err := authService.AnnounceSetup(context.Background()); err != nil {
		log.Error("auth: setup code", "error", err)
	}
	authHandler := auth.NewHandler(authService, log)
	authHandler.Routes(mux)

	// vod serves paths without a prefix. Every /video request must carry a
	// valid signed token as its first segment; the middleware checks it and
	// strips it. vod's own Authorizer stays allow-all until accounts exist.
	// The byte counter sits inside the signer, so only media answered by vod is
	// counted, not the 401s the signer writes. The session tracker sits between
	// them: it needs the verified claim and sets the per-session byte sink.
	mux.Handle("/video/", http.StripPrefix("/video", a.Signer.Middleware(trackSessions(a.Sessions, a.MediaBytes.Wrap(a.Engine.Handler())))))
	// Anything else under /api/ is a JSON 404, never an HTML page.
	mux.Handle("/api/", api.Handle(func(http.ResponseWriter, *http.Request) error {
		return api.NotFound("no such endpoint")
	}, log))

	// Metrics wraps everything, recoverer included, so a panic answered with a
	// 500 is counted as a 500.
	return &Server{mux: mux, handler: a.Metrics.Middleware(recoverer(log, accessLog(log, authHandler.Authenticate(mux))))}
}

func (s *Server) ServeHTTP(w http.ResponseWriter, r *http.Request) { s.handler.ServeHTTP(w, r) }

// requireAdmin is the seam for admin authentication. Until accounts exist it
// lets every request through; PATCH /api/v1/admin/config keeps its own
// loopback gate, and the read endpoints stay open like the rest of the API.
func requireAdmin(next http.Handler) http.Handler { return next }

// adminRouter wraps every route a feature registers with requireAdmin, so a
// feature does not need to know about authentication.
type adminRouter struct{ api.Router }

func (r adminRouter) Handle(pattern string, h http.Handler) {
	r.Router.Handle(pattern, requireAdmin(h))
}

// Routes returns every registered route pattern, sorted.
func (s *Server) Routes() []string { return s.mux.Routes() }

func health(a *app.App) api.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) error {
		ctx, cancel := context.WithTimeout(r.Context(), 2*time.Second)
		defer cancel()
		if err := a.DB.PingContext(ctx); err != nil {
			a.Logger.Error("health check: database", "error", err)
			return api.Errorf(http.StatusServiceUnavailable, "unhealthy", "database unavailable")
		}
		api.WriteJSON(w, http.StatusOK, map[string]string{"status": "ok"})
		return nil
	}
}

// recoverer turns a handler panic into a JSON 500 and a log entry instead of a
// dropped connection. http.ErrAbortHandler is net/http's own way to abort a
// response and is passed through.
func recoverer(log *slog.Logger, next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		defer func() {
			p := recover()
			if p == nil {
				return
			}
			if p == http.ErrAbortHandler {
				panic(p)
			}
			log.Error("handler panic", "method", r.Method, "path", r.URL.Path, "panic", p, "stack", string(debug.Stack()))
			api.WriteError(w, log, api.Errorf(http.StatusInternalServerError, "internal", "internal error"))
		}()
		next.ServeHTTP(w, r)
	})
}

// statusWriter records the status code for the access log. Unwrap keeps
// http.ResponseController features (flush, deadlines) working.
type statusWriter struct {
	http.ResponseWriter
	status int
}

func (w *statusWriter) WriteHeader(code int) {
	if w.status == 0 {
		w.status = code
	}
	w.ResponseWriter.WriteHeader(code)
}

func (w *statusWriter) Write(b []byte) (int, error) {
	if w.status == 0 {
		w.status = http.StatusOK
	}
	return w.ResponseWriter.Write(b)
}

func (w *statusWriter) Unwrap() http.ResponseWriter { return w.ResponseWriter }

// accessLog logs API requests only. Media requests are left unwrapped: there
// are many per playback, and vod's hooks are the place to observe them.
func accessLog(log *slog.Logger, next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if !strings.HasPrefix(r.URL.Path, "/api/") {
			next.ServeHTTP(w, r)
			return
		}
		start := time.Now()
		sw := &statusWriter{ResponseWriter: w}
		next.ServeHTTP(sw, r)
		log.Info("api request", "method", r.Method, "path", r.URL.Path, "status", sw.status, "duration", time.Since(start))
	})
}
