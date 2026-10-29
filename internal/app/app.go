// Package app is the composition root: it builds the services from a Config
// and hands them to whatever serves them. Nothing else in moss constructs
// another package's dependencies.
package app

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"log/slog"
	"os"
	"sync/atomic"
	"time"

	"github.com/kownip/moss/internal/accounts/access"
	"github.com/kownip/moss/internal/accounts/users"
	"github.com/kownip/moss/internal/admin/metricshistory"
	"github.com/kownip/moss/internal/admin/settings"
	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/metadata"
	"github.com/kownip/moss/internal/catalog/metadata/tmdb"
	"github.com/kownip/moss/internal/catalog/scan"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/db"
	"github.com/kownip/moss/internal/platform/jobs"
	"github.com/kownip/moss/internal/platform/metrics"
	"github.com/kownip/moss/internal/playback/activity"
	"github.com/kownip/moss/internal/playback/admission"
	"github.com/kownip/moss/internal/playback/mediabytes"
	"github.com/kownip/moss/internal/playback/progress"
	"github.com/kownip/moss/internal/playback/sessions"
	"github.com/kownip/moss/internal/playback/signedlink"
	"github.com/kownip/moss/internal/storage/local"
	"github.com/kownip/moss/internal/vodengine"
	"github.com/kownip/vod"
)

// Deps are the things New cannot build from configuration alone.
type Deps struct {
	// Engine probes and packages media. Nil means the real vod engine, built
	// over the catalog's files; tests inject a fake or the stub. An injected
	// engine belongs to the caller, which closes it.
	Engine vodengine.Engine
	// Logger receives logs from every service; nil means slog.Default().
	Logger *slog.Logger
	// TMDBBaseURL overrides the TMDB API address. Tests only; empty means the
	// real service.
	TMDBBaseURL string
}

// App holds the running services. Close releases them.
type App struct {
	Config config.Config
	Logger *slog.Logger
	DB     *sql.DB
	Store  *catalog.Store
	// Users holds accounts and sign-in sessions.
	Users *users.Service
	// Access holds roles and library grants.
	Access   *access.Service
	Engine   vodengine.Engine
	Jobs     *jobs.Runner
	Scans    *scan.Manager
	Metadata *metadata.Manager
	// Signer issues and verifies the tokens in /video links; the link lifetime
	// is read at issue time from playbackTTL.
	Signer   *signedlink.Signer
	Progress *progress.Store
	// Activity records what the vod engine serves and loads. It is always set,
	// even when the engine is injected and produces no events.
	Activity *activity.Recorder
	// Metrics holds the process counters served at GET /metrics. The job
	// metrics are fed by Jobs as jobs finish.
	Metrics *metrics.Registry
	// MediaBytes counts the media bytes the /video/ handler writes. The
	// metrics endpoint reports the same total as moss_media_bytes_sent_total.
	MediaBytes *mediabytes.Counter
	// History holds the samples the metrics history endpoint serves. The
	// sampler writes one every 10 s from New until Close; history is lost on
	// restart.
	History *metricshistory.Ring
	// Sessions holds the open playback sessions the streams report. It is in
	// memory, so it starts empty and is lost on restart.
	Sessions *sessions.Registry
	// TranscodeLimit is the transcode admission limiter the playback endpoint
	// consults. It counts viewers and tracks vod's running processes.
	TranscodeLimit *admission.Limiter
	// Settings merges stored, environment and default settings and applies
	// changes live. The settings endpoint serves it.
	Settings *settings.Service
	// MetadataProviders lists the metadata sources this build registers and
	// whether each is configured. The dashboard reports them; outcomes per
	// provider are not tracked.
	MetadataProviders []MetadataProviderInfo
	// StartedAt is when this App was built; the dashboard reports uptime from it.
	StartedAt time.Time

	ownsEngine    bool
	stopScheduler func()
	stopSampler   func()
	playbackTTL   atomic.Int64 // nanoseconds; read at link issue time
}

// MetadataProviderInfo describes one metadata source for the dashboard.
type MetadataProviderInfo struct {
	Name       string
	Configured bool
}

// New creates the data directory, opens the database and applies migrations,
// then wires the catalog, the scanner and the metadata service. It validates
// cfg, so callers need not.
func New(ctx context.Context, cfg config.Config, deps Deps) (*App, error) {
	// A hand-built Config may leave the zero value; config.Load always sets it.
	if cfg.JobConcurrency == 0 {
		cfg.JobConcurrency = config.DefaultJobConcurrency
	}
	if cfg.JobLogEntries == 0 {
		cfg.JobLogEntries = config.DefaultJobLogEntries
	}
	if err := cfg.Validate(); err != nil {
		return nil, err
	}
	if err := os.MkdirAll(cfg.DataDir, 0o755); err != nil {
		return nil, fmt.Errorf("app: data dir: %w", err)
	}

	database, err := db.Open(cfg)
	if err != nil {
		return nil, err
	}
	if err := db.Migrate(ctx, database); err != nil {
		_ = database.Close()
		return nil, err
	}
	userService := users.NewService(users.NewStore(database))
	accessService := access.NewService(access.NewStore(database), userService)
	store := catalog.NewStore(database)

	// Stored settings are loaded after the environment and beat it. Keep the
	// environment/default configuration too: the settings service uses it to
	// report the source and to fall back when a stored value is reset.
	settingsStore := settings.NewStore(database)
	stored, err := settingsStore.All(ctx)
	if err != nil {
		_ = database.Close()
		return nil, err
	}
	envCfg := cfg
	ignoredWorkDir, err := ignoreUnusableWorkDir(ctx, deps.Logger, store, stored)
	if err != nil {
		_ = database.Close()
		return nil, err
	}
	cfg, err = config.ApplyStored(cfg, stored)
	if err != nil {
		_ = database.Close()
		return nil, err
	}
	if err := cfg.Validate(); err != nil {
		_ = database.Close()
		return nil, err
	}

	levelVar := new(slog.LevelVar)
	levelVar.Set(slogLevel(cfg.LogLevel))
	logger := deps.Logger
	if logger == nil {
		logger = slog.Default()
	}
	logger = slog.New(&levelHandler{next: logger.Handler(), level: levelVar})
	// Transcoding stays off unless MOSS_FFMPEG_PATH names a binary, so these
	// are the settings every playback answer is decided by.
	logger.Info("transcode settings",
		"enabled", cfg.FFmpegPath != "",
		"ffmpeg_path", cfg.FFmpegPath,
		"work_dir", cfg.TranscodeWorkDir,
		"cache_bytes", cfg.TranscodeCacheBytes,
		"max_concurrent", cfg.TranscodeMaxConcurrent,
		"max_streams", cfg.TranscodeMaxStreams,
	)

	ttl := cfg.PlaybackLinkTTL
	if ttl == 0 {
		ttl = config.DefaultPlaybackLinkTTL
	}

	registry := metrics.New()
	transcodeHook, transcodeRejected := recordTranscodes(registry)
	mediaBytes := recordMediaBytes(registry)
	sessionIdle, sessionDrop := cfg.SessionIdle, cfg.SessionDrop
	if sessionIdle == 0 {
		sessionIdle = config.DefaultSessionIdle
	}
	if sessionDrop == 0 {
		sessionDrop = config.DefaultSessionDrop
	}
	sessionReg := sessions.New(sessionIdle, sessionDrop)

	history := metricshistory.NewRing()
	sampler := metricshistory.NewSampler(history, metricshistory.NewCPU(), mediaBytes, logger)
	sampler.OnSample = recordProcessCPU(registry)
	sampler.Streams = func() (int, int) { return sessionReg.Counts(time.Now()) }
	limit := admission.New(cfg.TranscodeMaxStreams, cfg.TranscodeMaxConcurrent, ttl,
		admission.WithOnReject(transcodeRejected))

	recorder := activity.New(logger, activity.Options{})
	hooks := recorder.Hooks()
	activityTranscode := hooks.OnTranscode
	hooks.OnTranscode = func(e vodengine.TranscodeEvent) {
		if activityTranscode != nil {
			activityTranscode(e)
		}
		limit.Observe(e)
		transcodeHook(e)
	}

	engine, ownsEngine := deps.Engine, false
	if engine == nil {
		built, err := newVodEngine(cfg, database, store, logger, hooks)
		if err != nil {
			_ = recorder.Close()
			_ = database.Close()
			return nil, err
		}
		engine, ownsEngine = built, true
	}

	runner := jobs.NewRunner()
	runner.MaxRunningPerKind = cfg.JobConcurrency
	runner.MaxLogEntries = cfg.JobLogEntries
	runner.Logger = logger
	runner.OnFinish = recordJobs(registry)

	scanner := scan.New(store, engine)
	scanner.Logger = logger

	// The provider is always registered: without a key it answers
	// ErrNotConfigured and the service skips it, so no request is ever made.
	provider := tmdb.New(tmdb.Config{APIKey: cfg.TMDBAPIKey, BaseURL: deps.TMDBBaseURL})
	svc := metadata.NewService(store, []metadata.Provider{provider}, metadata.Config{
		DataDir: cfg.DataDir,
		Logger:  logger,
	})
	providerInfos := []MetadataProviderInfo{
		{Name: provider.Name(), Configured: cfg.TMDBAPIKey.IsSet()},
	}

	signer, err := signedlink.New(cfg.SigningKey)
	if err != nil {
		if ownsEngine {
			_ = engine.Close()
		}
		_ = recorder.Close()
		_ = database.Close()
		return nil, fmt.Errorf("app: %w", err)
	}

	scans := scan.NewManager(scanner, runner)

	// Periodic rescans only start scans; a metadata refresh stays manual.
	stopScheduler := scan.NewScheduler(store, scans, logger).Start(context.Background())

	stopSampler := sampler.Start(context.Background())

	a := &App{
		Config:   cfg,
		Logger:   logger,
		DB:       database,
		Store:    store,
		Users:    userService,
		Access:   accessService,
		Engine:   engine,
		Jobs:     runner,
		Scans:    scans,
		Metadata: metadata.NewManager(svc, runner),

		Signer:     signer,
		Progress:   progress.NewStore(database, nil),
		Activity:   recorder,
		Metrics:    registry,
		MediaBytes: mediaBytes,
		History:    history,
		Sessions:   sessionReg,

		TranscodeLimit:    limit,
		MetadataProviders: providerInfos,
		StartedAt:         time.Now().UTC(),

		ownsEngine:    ownsEngine,
		stopScheduler: stopScheduler,
		stopSampler:   stopSampler,
	}
	a.playbackTTL.Store(int64(ttl))
	a.Settings = settings.NewService(envCfg, settingsStore, settingsApplier{
		runner:  runner,
		limiter: limit,
		level:   levelVar,
		ttl:     &a.playbackTTL,
	}, settings.Options{
		RunningWorkDir: cfg.TranscodeWorkDir,
		IgnoredWorkDir: ignoredWorkDir,
		Libraries:      libraryRoots{store: store},
	})
	return a, nil
}

// settingsApplier applies a stored setting change to the live components. The
// runner and the admission limiter keep running work; only the next job or
// stream sees the new cap.
type settingsApplier struct {
	runner  *jobs.Runner
	limiter *admission.Limiter
	level   *slog.LevelVar
	ttl     *atomic.Int64
}

func (a settingsApplier) SetJobConcurrency(n int) { a.runner.SetMaxRunningPerKind(n) }

func (a settingsApplier) SetJobLogEntries(n int) { a.runner.SetMaxLogEntries(n) }

func (a settingsApplier) SetLogLevel(level slog.Level) { a.level.Set(level) }

func (a settingsApplier) SetTranscodeMaxStreams(n int) { a.limiter.SetMaxStreams(n) }

func (a settingsApplier) SetTranscodeMaxConcurrent(n int) { a.limiter.SetMaxConcurrent(n) }

func (a settingsApplier) SetPlaybackLinkTTL(ttl time.Duration) {
	if ttl == 0 {
		ttl = config.DefaultPlaybackLinkTTL
	}
	a.ttl.Store(int64(ttl))
	a.limiter.SetTTL(ttl)
}

// libraryRoots lists library root paths from the catalog for the settings
// service, which keeps the transcode work dir out of them.
type libraryRoots struct {
	store *catalog.Store
}

func (l libraryRoots) RootPaths(ctx context.Context) ([]string, error) {
	libraries, err := l.store.ListLibraries(ctx)
	if err != nil {
		return nil, err
	}
	roots := make([]string, 0, len(libraries))
	for _, library := range libraries {
		roots = append(roots, library.RootPath)
	}
	return roots, nil
}

// ignoreUnusableWorkDir checks the stored transcode work dir against the
// libraries and the disk. An unusable one is removed from stored, so the
// environment or default applies for this run, and returned so the settings
// report it. The row stays in the database.
func ignoreUnusableWorkDir(ctx context.Context, logger *slog.Logger, store *catalog.Store, stored map[string]string) (string, error) {
	const key = "MOSS_TRANSCODE_WORK_DIR"
	raw, ok := stored[key]
	if !ok {
		return "", nil
	}
	roots, err := libraryRoots{store: store}.RootPaths(ctx)
	if err != nil {
		return "", fmt.Errorf("app: library roots: %w", err)
	}
	if err := settings.CheckStoredWorkDir(raw, roots); err != nil {
		if logger == nil {
			logger = slog.Default()
		}
		logger.Warn("stored setting ignored; using the environment or default for this run",
			"key", key, "stored", raw, "reason", err.Error())
		delete(stored, key)
		return raw, nil
	}
	return "", nil
}

// PlaybackLinkTTL is how long a link issued now stays valid. It is read for
// every new link, so a settings change applies without a restart.
func (a *App) PlaybackLinkTTL() time.Duration {
	return time.Duration(a.playbackTTL.Load())
}

// newVodEngine builds the real vod engine over the catalog: vod asks the local
// Source for a file by its video_files id, and keeps its MKV index in the same
// database. The Authorizer is nil, which vod treats as "allow every request";
// real checks arrive with accounts.
func newVodEngine(cfg config.Config, database *sql.DB, store *catalog.Store, logger *slog.Logger, hooks vodengine.Hooks) (*vod.Engine, error) {
	dialect := vod.IndexSQLite
	if cfg.DBDriver == "postgres" {
		dialect = vod.IndexPostgres
	}
	engine, err := vod.New(vod.Options{
		Source:            local.New(store),
		SegmentDurationMS: cfg.SegmentDurationMS,
		// FFmpegPath "" keeps transcoding off; vod checks the binary at New
		// and fails startup when it is missing or unusable.
		Transcode: vodengine.TranscodeOptions{
			FFmpegPath:    cfg.FFmpegPath,
			WorkDir:       cfg.TranscodeWorkDir,
			CacheBytes:    cfg.TranscodeCacheBytes,
			MaxConcurrent: cfg.TranscodeMaxConcurrent,
		},
		IndexDB:      database,
		IndexDialect: dialect,
		Logger:       logger,
		Hooks:        hooks,
	})
	if err != nil {
		return nil, fmt.Errorf("app: vod engine: %w", err)
	}
	return engine, nil
}

// Close stops running jobs, waits for them, closes the engine if App built it,
// then the activity recorder and the database. The recorder goes first after
// the engine so hooks fired during engine shutdown still land.
func (a *App) Close() error {
	a.stopSampler()
	a.stopScheduler()
	a.Jobs.Close()
	var engineErr error
	if a.ownsEngine {
		engineErr = a.Engine.Close()
	}
	return errors.Join(engineErr, a.Activity.Close(), a.DB.Close())
}

// Busy reports whether a scan or metadata refresh is queued, running or paused
// for the library, so it is not deleted underneath the job.
func (a *App) Busy(libraryID string) bool {
	if j, ok := a.Scans.Latest(libraryID); ok && activeState(j.State) {
		return true
	}
	if j, ok := a.Metadata.Latest(libraryID); ok && activeState(j.State) {
		return true
	}
	return false
}

func activeState(state jobs.State) bool {
	return state == jobs.StateQueued || state == jobs.StateRunning || state == jobs.StatePaused
}
