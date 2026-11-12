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
	"github.com/kownip/moss/internal/accounts/preferences"
	"github.com/kownip/moss/internal/admin/accessadmin"
	"github.com/kownip/moss/internal/admin/adminsearch"
	"github.com/kownip/moss/internal/admin/dashboard"
	"github.com/kownip/moss/internal/admin/fs"
	"github.com/kownip/moss/internal/admin/hardware"
	"github.com/kownip/moss/internal/admin/jobsapi"
	"github.com/kownip/moss/internal/admin/metricshistory"
	"github.com/kownip/moss/internal/admin/settings"
	"github.com/kownip/moss/internal/admin/streams"
	"github.com/kownip/moss/internal/admin/useradmin"
	"github.com/kownip/moss/internal/app"
	"github.com/kownip/moss/internal/catalog/browse"
	"github.com/kownip/moss/internal/catalog/collections"
	"github.com/kownip/moss/internal/catalog/libraries"
	"github.com/kownip/moss/internal/catalog/search"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/identity"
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
const SpecVersion = "0.35.0"

func New(a *app.App) *Server {
	log := a.Logger
	mux := api.NewMux()
	gated := gate{mux}

	mux.Handle("GET /healthz", api.Handle(health(a), log))
	mux.Handle("GET /api/v1/server", api.Handle(serverInfo(a), log))
	gated.Handle("GET /openapi.yaml", serveSpec(log, "application/yaml; charset=utf-8", specYAML))
	gated.Handle("GET /openapi.json", serveSpec(log, "application/json; charset=utf-8", specJSON))
	mux.Handle("GET /metrics", a.Metrics.Handler())
	libraries.New(a.Store, log).WithDelete(a, a.Engine, a.Config.DataDir).WithAccess(a.Access).
		WithDefaultScanInterval(a.LibraryScanIntervalDefault).Routes(gated)
	browse.New(a.Store, a.Config.DataDir, log).WithAccess(a.Access).Routes(gated)
	collections.New(a.Store, log).WithAccess(a.Access).Routes(gated)
	search.NewHandler(a.Search, log).WithAccess(a.Access).WithTitles(a.Store).
		WithOnline(a.Online).WithSettings(userSettingEntries()).Routes(gated)
	adminsearch.New(adminSearchSources(a), log).Routes(gated)
	jobs := jobsapi.New(a.Tasks, log).WithScans(a.Scans).WithMetadata(a.Metadata).WithReindex(a.Reindex).
		WithTitles(a.Store).WithLibraries(a.Store)
	jobs.Routes(gated)
	start.New(start.CatalogItems(a.Store), a.Engine, a.Signer, a.PlaybackLinkTTL(), log,
		start.WithProgress(progress.NewResumeLookup(a.Progress, log).WithThresholds(a.Thresholds)),
		start.WithDefaults(a.PlaybackDefaults),
		start.WithUserPreferences(start.StoredPreferences(a.Preferences)),
		start.WithAccess(a.Access, a.Store),
		start.WithProber(a.Scanner, start.DefaultProbeTimeout),
		start.WithAdmission(a.TranscodeLimit),
		start.WithTTLProvider(a.PlaybackLinkTTL),
		start.WithSessions(startSessions{a.Sessions})).Routes(gated)
	progress.New(a.Progress, progress.CatalogItems(a.Store), log).WithAccess(a.Access, a.Store).WithThresholds(a.Thresholds).Routes(gated)
	preferences.New(a.Preferences, log).Routes(gated)
	a.Activity.Routes(gated)
	settings.New(a.Settings, log).Routes(gated)
	metricshistory.New(a.History, log).Routes(gated)
	fs.New(log).Routes(gated)
	hardware.New(a.Engine, log).Routes(gated)
	useradmin.New(a.Users, a.Access, log).Routes(gated)
	accessadmin.New(a.Access, log).Routes(gated)
	streamsSection := streams.New(sessionViews{reg: a.Sessions, names: displayNames(a)}, log,
		streams.WithPositions(progressPositions{store: a.Progress, log: log}))
	streamsSection.Routes(gated)
	dashboard.New(dashboard.Sources{
		Ping:          a.DB.PingContext,
		Libraries:     a.Store.ListLibraries,
		LibraryCounts: a.Store.LibraryCounts,
		Server: func() dashboard.ServerInfo {
			return dashboard.ServerInfo{
				Name:        a.ServerName(),
				Version:     app.BuildVersion(),
				SpecVersion: SpecVersion,
				StartedAt:   a.StartedAt,
			}
		},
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
		Jobs: func(ctx context.Context, recent int) (dashboard.JobsSummary, error) {
			running, paused, queued, items, err := jobs.Summary(ctx, recent)
			return dashboard.JobsSummary{Running: running, Paused: paused, Queued: queued, Recent: items}, err
		},
	}, log).Routes(gated)

	authService := auth.New(a.Users, auth.Config{
		TTL: a.Config.AuthSessionTTL, MaxAge: a.Config.AuthSessionMaxAge, CookieSecure: a.Config.CookieSecure,
		SetupCode: a.Config.SetupCode.Reveal(),
	}, log)
	if err := authService.AnnounceSetup(context.Background()); err != nil {
		log.Error("auth: setup code", "error", err)
	}
	authHandler := auth.NewHandler(authService, log)
	authHandler.Routes(gated)

	// vod serves paths without a prefix. Every /video request must carry a
	// valid signed token as its first segment; the middleware checks it and
	// strips it. vod's own Authorizer stays allow-all: the signed link is its authority.
	// The byte counter sits inside the signer, so only media answered by vod is
	// counted, not the 401s the signer writes. The session tracker sits between
	// them: it needs the verified claim and sets the per-session byte sink.
	mux.Handle("/video/", http.StripPrefix("/video", a.Signer.Middleware(trackSessions(a.Sessions, a.MediaBytes.Wrap(a.Engine.Handler())))))
	// Anything else under /api/ is a JSON 404, never an HTML page.
	mux.Handle("/api/", api.Handle(func(http.ResponseWriter, *http.Request) error {
		return api.NotFound("no such endpoint")
	}, log))

	mountWebApp(mux, a.Config.WebDir)

	// Metrics wraps everything, recoverer included, so a panic answered with a
	// 500 is counted as a 500.
	return &Server{mux: mux, handler: a.Metrics.Middleware(recoverer(log, accessLog(log, authHandler.Authenticate(mux))))}
}

func (s *Server) ServeHTTP(w http.ResponseWriter, r *http.Request) { s.handler.ServeHTTP(w, r) }

// publicRoutes are registered without a session check: the health check, the
// metrics scrape, the sign-in and setup endpoints, and logout (which answers
// 204 whether or not a session was presented). /video/ and the /api/ fallback
// are registered on the mux directly; the signed link is /video/'s authority.
var publicRoutes = map[string]bool{
	"GET /healthz":             true,
	"GET /api/v1/server":       true,
	"GET /metrics":             true,
	"POST /api/v1/auth/login":  true,
	"POST /api/v1/auth/logout": true,
	"GET /api/v1/auth/setup":   true,
	"POST /api/v1/auth/setup":  true,
}

// adminRoutes are the operations only an administrator may call. Every other
// route needs a signed-in user. openapi_test.go checks this list against the
// operations the spec tags admin-only.
var adminRoutes = map[string]bool{
	"GET /api/v1/admin/dashboard":             true,
	"GET /api/v1/admin/config":                true,
	"PATCH /api/v1/admin/config":              true,
	"GET /api/v1/admin/metrics":               true,
	"GET /api/v1/admin/streams":               true,
	"GET /api/v1/admin/fs":                    true,
	"GET /api/v1/admin/transcode/hardware":    true,
	"GET /api/v1/admin/users":                 true,
	"POST /api/v1/admin/users":                true,
	"GET /api/v1/admin/users/{id}":            true,
	"PATCH /api/v1/admin/users/{id}":          true,
	"GET /api/v1/admin/users/{id}/roles":      true,
	"PUT /api/v1/admin/users/{id}/roles":      true,
	"GET /api/v1/admin/roles":                 true,
	"POST /api/v1/admin/roles":                true,
	"PATCH /api/v1/admin/roles/{id}":          true,
	"DELETE /api/v1/admin/roles/{id}":         true,
	"GET /api/v1/admin/libraries/{id}/access": true,
	"GET /api/v1/admin/search":                true,
	"PUT /api/v1/admin/libraries/{id}/access": true,
	"GET /api/v1/activity":                    true,
	"POST /api/v1/libraries":                  true,
	"PATCH /api/v1/libraries/{id}":            true,
	"DELETE /api/v1/libraries/{id}":           true,
	"GET /openapi.yaml":                       true,
	"GET /openapi.json":                       true,

	"GET /api/v1/jobs":                             true,
	"GET /api/v1/jobs/{id}":                        true,
	"GET /api/v1/jobs/{id}/logs":                   true,
	"GET /api/v1/jobs/{id}/tasks":                  true,
	"POST /api/v1/jobs/{id}/cancel":                true,
	"POST /api/v1/jobs/{id}/pause":                 true,
	"POST /api/v1/jobs/{id}/resume":                true,
	"POST /api/v1/jobs/{id}/promote":               true,
	"GET /api/v1/tasks/{id}":                       true,
	"POST /api/v1/tasks/{id}/retry":                true,
	"GET /api/v1/admin/queue":                      true,
	"GET /api/v1/admin/queue/logs/stream":          true,
	"POST /api/v1/admin/search/reindex":            true,
	"POST /api/v1/libraries/{id}/scan":             true,
	"GET /api/v1/libraries/{id}/scan":              true,
	"POST /api/v1/libraries/{id}/metadata/refresh": true,
	"GET /api/v1/libraries/{id}/metadata/refresh":  true,
	"POST /api/v1/metadata/{id}/refresh":           true,
	"GET /api/v1/libraries/{id}/files":             true,
}

// gate wraps each route a feature registers with the access its pattern
// needs, so a feature does not need to know about authentication.
type gate struct{ api.Router }

func (g gate) Handle(pattern string, h http.Handler) {
	switch {
	case publicRoutes[pattern]:
	case adminRoutes[pattern]:
		h = requireUser(requireAdmin(h))
	default:
		h = requireUser(h)
	}
	g.Router.Handle(pattern, h)
}

// requireUser answers 401 unauthenticated unless auth.Authenticate put a user
// in the context.
func requireUser(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if _, ok := identity.UserFrom(r.Context()); !ok {
			api.WriteError(w, nil, api.Errorf(http.StatusUnauthorized, "unauthenticated", "sign in required"))
			return
		}
		next.ServeHTTP(w, r)
	})
}

// requireAdmin answers 403 forbidden unless the signed-in user is an admin. It
// runs after requireUser.
func requireAdmin(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if user, _ := identity.UserFrom(r.Context()); !user.IsAdmin {
			api.WriteError(w, nil, api.Errorf(http.StatusForbidden, "forbidden", "administrator access required"))
			return
		}
		next.ServeHTTP(w, r)
	})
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

// serverInfoBody is what GET /api/v1/server answers. Name is empty when
// MOSS_SERVER_NAME is unset; clients then show "moss".
type serverInfoBody struct {
	Name        string `json:"name"`
	Version     string `json:"version"`
	SpecVersion string `json:"spec_version"`
}

// serverInfo answers what a client shows before anyone signs in. It is
// read-only and says nothing about libraries, users or the admin dashboard.
func serverInfo(a *app.App) api.HandlerFunc {
	return func(w http.ResponseWriter, _ *http.Request) error {
		api.WriteJSON(w, http.StatusOK, serverInfoBody{
			Name:        a.ServerName(),
			Version:     app.BuildVersion(),
			SpecVersion: SpecVersion,
		})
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

// displayNames looks a user's display name up for the streams section.
func displayNames(a *app.App) func(string) (string, bool) {
	return func(id string) (string, bool) {
		user, err := a.Users.ByID(context.Background(), id)
		if err != nil {
			return "", false
		}
		return user.DisplayName, true
	}
}
