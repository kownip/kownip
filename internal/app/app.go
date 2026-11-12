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
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/kownip/moss/internal/accounts/access"
	"github.com/kownip/moss/internal/accounts/preferences"
	"github.com/kownip/moss/internal/accounts/users"
	"github.com/kownip/moss/internal/admin/metricshistory"
	"github.com/kownip/moss/internal/admin/settings"
	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/metadata"
	"github.com/kownip/moss/internal/catalog/metadata/tmdb"
	"github.com/kownip/moss/internal/catalog/scan"
	"github.com/kownip/moss/internal/catalog/search"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/db"
	"github.com/kownip/moss/internal/platform/metrics"
	"github.com/kownip/moss/internal/platform/tasks"
	"github.com/kownip/moss/internal/playback/activity"
	"github.com/kownip/moss/internal/playback/admission"
	"github.com/kownip/moss/internal/playback/mediabytes"
	"github.com/kownip/moss/internal/playback/progress"
	"github.com/kownip/moss/internal/playback/selection"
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
	Access *access.Service
	Engine vodengine.Engine
	// Search is the in-app search index over the catalog; Online asks the
	// metadata providers for titles no library holds.
	Search *search.Index
	Online *search.Online
	// Tasks runs the background work (scan, probe; metadata and reindex
	// later). New starts it and Close stops it. Scans starts scan jobs.
	Tasks *tasks.Scheduler
	Scans *scan.Starter
	// Scanner probes one file on demand for playback.
	Scanner *scan.Scanner
	// Metadata starts library and per-title metadata work; Reindex rebuilds the
	// search index as a job.
	Metadata *metadata.Tasks
	Reindex  *search.Starter
	// Signer issues and verifies the tokens in /video links; the link lifetime
	// is read at issue time from playbackTTL.
	Signer   *signedlink.Signer
	Progress *progress.Store
	// Thresholds are the resume minimum and watched threshold, and
	// PlaybackDefaults the track defaults for requests that leave them open.
	// Settings changes update both live.
	Thresholds       *progress.Thresholds
	PlaybackDefaults *selection.DefaultsHolder
	// serverName and libraryScanInterval hold the live server name and the
	// new-library scan interval; ServerName and LibraryScanIntervalDefault read them.
	serverName          *atomic.Pointer[string]
	libraryScanInterval *atomic.Int64
	// Preferences holds per-user preferences such as the subtitle style.
	Preferences *preferences.Store
	// Activity records what the vod engine serves and loads. It is always set,
	// even when the engine is injected and produces no events.
	Activity *activity.Recorder
	// Metrics holds the process counters served at GET /metrics.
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

	taskLive      *taskSettings
	ownsEngine    bool
	stopScheduler func()
	stopSampler   func()
	stopSweep     func()
	stopTasks     func()
	stopScanTimer func()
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

	// The search index is derived from the catalog: built on first start and
	// whenever its schema changes, then kept in step by every catalog write.
	searchIndex := search.New(database)
	rebuilt, err := searchIndex.EnsureSchema(ctx)
	if err != nil {
		_ = database.Close()
		return nil, err
	}
	if rebuilt {
		logger.Info("search: index built from the catalog")
	}
	searchIndex.SetAliasFilter(splitList(cfg.SearchAliasLanguages), splitList(cfg.SearchAliasCountries))
	store.SetIndexer(searchIndex)
	// Catalogs from before migration 0008 get their titles_metadata rows.
	if n, err := store.BackfillTitleMetadata(ctx, "tmdb"); err != nil {
		_ = database.Close()
		return nil, err
	} else if n > 0 {
		logger.Info("search: linked titles to title metadata", "items", n)
	}
	// Catalogs from before migration 0010 get the numeric rating the title
	// lists sort by.
	if n, err := store.BackfillRatings(ctx); err != nil {
		_ = database.Close()
		return nil, err
	} else if n > 0 {
		logger.Info("titles: filled ratings", "items", n)
	}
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

	scanner := scan.New(store, engine)

	taskLive := newTaskSettings(cfg)
	// The provider is always registered: without a key it answers
	// ErrNotConfigured and the service skips it, so no request is ever made.
	tmdbBase := deps.TMDBBaseURL
	if tmdbBase == "" {
		tmdbBase = cfg.TMDBBaseURL
	}
	provider := tmdb.New(tmdb.Config{
		APIKey:   cfg.TMDBAPIKey,
		BaseURL:  tmdbBase,
		Language: cfg.MetadataLanguage,
		Region:   cfg.MetadataCountry,
		Limiter:  taskLive.limiter,
	})
	svc := metadata.NewService(store, []metadata.Provider{provider}, metadata.Config{
		DataDir: cfg.DataDir,
		Logger:  logger,
	})
	providerInfos := []MetadataProviderInfo{
		{Name: provider.Name(), Configured: cfg.TMDBAPIKey.IsSet()},
	}

	onTaskStart, onTaskFinish := recordTasks(registry)
	taskSched := tasks.New(tasks.Options{
		Store:    tasks.NewStore(database),
		Logger:   logger,
		Sizes:    taskLive.sizes,
		AgeAfter: taskLive.ageAfter,
		OnStart:  onTaskStart,
		OnFinish: onTaskFinish,
	})
	taskLive.sched = taskSched
	registerLaneGauges(registry, taskSched)
	scan.Register(taskSched, scanner)
	metaTasks := metadata.Register(taskSched, svc, metadata.Deps{Feeds: []metadata.ChangesProvider{provider}})
	search.Register(taskSched, searchIndex)
	stopSched := startTasks(taskSched, logger)
	stopTimers := goStop(
		func(ctx context.Context) { metaTasks.RunTimed(ctx, 0) },
		func(ctx context.Context) {
			if cfg.TMDBAPIKey.IsSet() {
				if err := metaTasks.EnqueueCreditsBackfill(ctx); err != nil {
					logger.Error("credits backfill enqueue failed", "err", err)
				}
			}
		},
		func(ctx context.Context) { taskSched.RunPrune(ctx, taskLive.prunePolicy) },
	)
	stopTasks := func() { stopTimers(); stopSched() }
	scans := scan.NewStarter(taskSched, store)
	// Timed scans start at the normal level; a metadata refresh stays manual.
	stopScanTimer := scan.NewTimer(store, scans, logger).Start(context.Background())

	signer, err := signedlink.New(cfg.SigningKey)
	if err != nil {
		if ownsEngine {
			_ = engine.Close()
		}
		_ = recorder.Close()
		_ = database.Close()
		return nil, fmt.Errorf("app: %w", err)
	}

	searchPolicy := &atomic.Pointer[search.OnlinePolicy]{}
	searchPolicy.Store(&search.OnlinePolicy{UsersAllowed: !cfg.SearchOnlineUsersDenied, PerMinute: cfg.SearchOnlinePerMinute})
	online := search.NewOnline(searchIndex, store, onlineProviders([]metadata.Provider{provider}),
		func() search.OnlinePolicy { return *searchPolicy.Load() })

	stopSampler := sampler.Start(context.Background())

	// Provider data in titles_metadata is fetched again or deleted before it
	// outlives TMDB's cache limit; the setting applies at the next sweep.
	metadataMaxAge := &atomic.Int64{}
	metadataMaxAge.Store(int64(cfg.TitleMetadataMaxAge))
	stopSweep := startTitleSweep(svc, metadataMaxAge, logger)

	// A zero watched threshold is unset, as in a Config built by hand: the
	// settings registry never stores 0 there (its minimum is 1).
	resumeMax := cfg.ResumeMaxPercent
	if resumeMax == 0 {
		resumeMax = progress.DefaultResumeMaxPercent
	}
	thresholds := progress.NewThresholds(cfg.ResumeMinPercent, resumeMax)
	playbackDefaults := selection.NewDefaultsHolder(selectionDefaults(cfg))
	serverName := &atomic.Pointer[string]{}
	serverName.Store(&cfg.ServerName)
	libraryScanInterval := &atomic.Int64{}
	libraryScanInterval.Store(int64(config.ScanIntervalSeconds(cfg.LibraryScanInterval)))

	a := &App{
		Config:  cfg,
		Logger:  logger,
		DB:      database,
		Store:   store,
		Users:   userService,
		Access:  accessService,
		Engine:  engine,
		Search:  searchIndex,
		Online:  online,
		Tasks:   taskSched,
		Scans:   scans,
		Scanner: scanner,

		Metadata: metaTasks,
		Reindex:  search.NewStarter(taskSched),

		Signer:              signer,
		Progress:            progress.NewStore(database, nil),
		Thresholds:          thresholds,
		PlaybackDefaults:    playbackDefaults,
		serverName:          serverName,
		libraryScanInterval: libraryScanInterval,
		Preferences:         preferences.NewStore(database, nil),
		Activity:            recorder,
		Metrics:             registry,
		MediaBytes:          mediaBytes,
		History:             history,
		Sessions:            sessionReg,

		TranscodeLimit:    limit,
		MetadataProviders: providerInfos,
		StartedAt:         time.Now().UTC(),

		ownsEngine:  ownsEngine,
		taskLive:    taskLive,
		stopSampler: stopSampler,
		stopSweep:   stopSweep,

		stopTasks:     stopTasks,
		stopScanTimer: stopScanTimer,
	}
	a.playbackTTL.Store(int64(ttl))
	a.Settings = settings.NewService(envCfg, settingsStore, settingsApplier{
		limiter: limit,
		level:   levelVar,
		ttl:     &a.playbackTTL,
		search:  searchIndex,
		policy:  searchPolicy,
		maxAge:  metadataMaxAge,
		tasks:   taskLive,

		thresholds: thresholds,
		defaults:   playbackDefaults,

		serverName:          serverName,
		libraryScanInterval: libraryScanInterval,

		engine: engine,
		log:    logger,
	}, settings.Options{
		RunningWorkDir: cfg.TranscodeWorkDir,
		IgnoredWorkDir: ignoredWorkDir,
		Libraries:      libraryRoots{store: store},
	})
	return a, nil
}

// settingsApplier applies a stored setting change to the live components. The
// admission limiter keeps running work; only the next stream sees the new cap.
type settingsApplier struct {
	limiter *admission.Limiter
	level   *slog.LevelVar
	ttl     *atomic.Int64
	search  *search.Index
	policy  *atomic.Pointer[search.OnlinePolicy]
	maxAge  *atomic.Int64
	tasks   *taskSettings

	thresholds *progress.Thresholds
	defaults   *selection.DefaultsHolder

	serverName          *atomic.Pointer[string]
	libraryScanInterval *atomic.Int64

	engine vodengine.Engine
	log    *slog.Logger
}

// hardwareSetter is what the real vod engine offers beyond vodengine.Engine: a
// stub or an injected engine does not, and then there is nothing to change.
type hardwareSetter interface {
	SetHardware(vodengine.HWSettings) error
}

// SetHardware gives vod the hardware settings. It applies to streams that start
// afterwards; a new device starts a probe in the background.
func (a settingsApplier) SetHardware(h settings.HardwareSettings) {
	e, ok := a.engine.(hardwareSetter)
	if !ok {
		return
	}
	err := e.SetHardware(vodengine.HWSettings{Accel: h.Mode, Device: h.Device, Decode: h.Decode, MaxSessions: h.MaxSessions, Prefer: h.Prefer})
	if err != nil && a.log != nil {
		a.log.Warn("hardware settings not applied", "err", err)
	}
}

// SetServerSetting applies a server or library default change: the dashboard
// name at once, and the scan interval for libraries created from now on.
func (a settingsApplier) SetServerSetting(key string, v config.SettingValue) {
	switch key {
	case "MOSS_SERVER_NAME":
		name := v.String
		a.serverName.Store(&name)
	case "MOSS_LIBRARY_SCAN_INTERVAL":
		a.libraryScanInterval.Store(int64(config.ScanIntervalSeconds(v.String)))
	}
}

// ServerName returns the name the admin dashboard shows, empty for none.
func (a *App) ServerName() string {
	if name := a.serverName.Load(); name != nil {
		return *name
	}
	return ""
}

// LibraryScanIntervalDefault returns the scan interval, in seconds, that a new
// library gets when its create request names none.
func (a *App) LibraryScanIntervalDefault() int {
	return int(a.libraryScanInterval.Load())
}

// selectionDefaults maps the playback settings in cfg to the track defaults.
func selectionDefaults(cfg config.Config) selection.Defaults {
	return selection.Defaults{
		AudioLanguage:       cfg.AudioDefaultLanguage,
		AudioNoDefaultTrack: !cfg.AudioUseDefaultTrack,
		SubtitleLanguage:    cfg.SubtitleDefaultLanguage,
		SubtitleMode:        cfg.SubtitleDefaultMode,
	}
}

// SetPlaybackSetting applies a playback default change. The next playback
// request and the next progress update see it.
func (a settingsApplier) SetPlaybackSetting(key string, v config.SettingValue) {
	switch key {
	case "MOSS_RESUME_MIN_PERCENT":
		a.thresholds.SetMin(v.Integer)
	case "MOSS_RESUME_MAX_PERCENT":
		a.thresholds.SetMax(v.Integer)
	default:
		d := a.defaults.Get()
		switch key {
		case "MOSS_SUBTITLE_DEFAULT_LANGUAGE":
			d.SubtitleLanguage = v.String
		case "MOSS_SUBTITLE_DEFAULT_MODE":
			d.SubtitleMode = v.String
		case "MOSS_AUDIO_DEFAULT_LANGUAGE":
			d.AudioLanguage = v.String
		case "MOSS_AUDIO_USE_DEFAULT_TRACK":
			d.AudioNoDefaultTrack = v.String != "true"
		}
		a.defaults.Set(d)
	}
}

// SetSearchSetting applies a MOSS_SEARCH_* change: the online search policy
// at once, the alias filter to entries written from now on.
func (a settingsApplier) SetSearchSetting(key string, v config.SettingValue) {
	switch key {
	case "MOSS_SEARCH_ONLINE_FOR_USERS", "MOSS_SEARCH_ONLINE_PER_MINUTE":
		p := *a.policy.Load()
		if key == "MOSS_SEARCH_ONLINE_FOR_USERS" {
			p.UsersAllowed = v.String == "true"
		} else {
			p.PerMinute = v.Integer
		}
		a.policy.Store(&p)
	case "MOSS_SEARCH_METADATA_MAX_AGE":
		if d, err := time.ParseDuration(v.String); err == nil {
			a.maxAge.Store(int64(d))
		}
	case "MOSS_SEARCH_ALIAS_LANGUAGES", "MOSS_SEARCH_ALIAS_COUNTRIES":
		langs, countries := a.search.AliasFilter()
		if key == "MOSS_SEARCH_ALIAS_LANGUAGES" {
			langs = splitList(v.String)
		} else {
			countries = splitList(v.String)
		}
		a.search.SetAliasFilter(langs, countries)
	}
}

// splitList splits a comma-separated setting into its trimmed parts.
func splitList(s string) []string {
	var out []string
	for _, p := range strings.Split(s, ",") {
		if p = strings.TrimSpace(p); p != "" {
			out = append(out, p)
		}
	}
	return out
}

// onlineProvider adapts a metadata provider to search.OnlineProvider.
type onlineProvider struct{ p metadata.Provider }

func onlineProviders(ps []metadata.Provider) []search.OnlineProvider {
	out := make([]search.OnlineProvider, 0, len(ps))
	for _, p := range ps {
		out = append(out, onlineProvider{p})
	}
	return out
}

func (o onlineProvider) Name() string { return o.p.Name() }

func (o onlineProvider) Search(ctx context.Context, kind, query string, year int) ([]search.OnlineResult, error) {
	q := metadata.Query{Title: query, Year: year}
	var (
		cands []metadata.Candidate
		err   error
	)
	switch kind {
	case search.KindMovie:
		cands, err = o.p.SearchMovie(ctx, q)
	case search.KindSeries:
		sp, ok := o.p.(metadata.SeriesProvider)
		if !ok {
			return nil, nil
		}
		cands, err = sp.SearchSeries(ctx, q)
	}
	if errors.Is(err, metadata.ErrNotConfigured) {
		return nil, search.ErrProviderNotConfigured
	}
	if err != nil {
		return nil, err
	}
	resolver, _ := o.p.(metadata.PosterResolver)
	out := make([]search.OnlineResult, 0, len(cands))
	for _, c := range cands {
		r := search.OnlineResult{ProviderID: c.ExternalID, Title: c.Title, OriginalTitle: c.OriginalTitle,
			OriginalLanguage: c.OriginalLanguage, Year: c.Year, Date: c.Date, Overview: c.Overview, Popularity: c.Popularity}
		if resolver != nil && c.PosterPath != "" {
			// A missing poster costs the result nothing.
			r.PosterURL, _ = resolver.PosterURL(ctx, c.PosterPath)
		}
		out = append(out, r)
	}
	return out, nil
}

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
			HWAccel:       cfg.HWAccel,
			HWDevice:      cfg.HWAccelDevice,
			HWDecode:      cfg.HWAccelDecode,
			HWMaxSessions: cfg.HWAccelMaxSessions,
			HWPrefer:      cfg.HWAccelPrefer,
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

// Close closes the engine if App built it, then the activity recorder and the
// database. The recorder goes first after the engine so hooks fired during
// engine shutdown still land.
func (a *App) Close() error {
	a.stopSampler()
	a.stopSweep()
	a.stopScanTimer()
	a.stopTasks()
	var engineErr error
	if a.ownsEngine {
		engineErr = a.Engine.Close()
	}
	return errors.Join(engineErr, a.Activity.Close(), a.DB.Close())
}

// startTasks runs the scheduler until the returned stop is called, which
// interrupts running tasks (they return to pending) and waits for them.
func startTasks(s *tasks.Scheduler, log *slog.Logger) func() {
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() {
		defer close(done)
		if err := s.Run(ctx); err != nil {
			log.Error("tasks: scheduler stopped", "error", err)
		}
	}()
	var once sync.Once
	return func() {
		once.Do(func() {
			cancel()
			s.Close()
			<-done
		})
	}
}

// Busy reports whether a scan or metadata job is queued, running or paused for
// the library, so it is not deleted underneath the job. A scheduler error
// counts as busy: the delete is refused rather than risked.
func (a *App) Busy(libraryID string) bool {
	for _, kind := range []string{scan.JobKind, metadata.JobKind} {
		_, active, err := a.Tasks.Store().ActiveJob(context.Background(), kind, libraryID)
		if err != nil || active {
			return true
		}
	}
	return false
}

// titleSweepEvery is how often expired provider data is swept; the first
// sweep waits titleSweepDelay so start-up stays quick.
const (
	titleSweepEvery = 24 * time.Hour
	titleSweepDelay = time.Minute
)

// startTitleSweep runs svc.SweepTitles on a timer until the returned stop is
// called.
func startTitleSweep(svc *metadata.Service, maxAge *atomic.Int64, log *slog.Logger) func() {
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() {
		defer close(done)
		wait := titleSweepDelay
		for {
			select {
			case <-ctx.Done():
				return
			case <-time.After(wait):
			}
			wait = titleSweepEvery
			res, err := svc.SweepTitles(ctx, time.Duration(maxAge.Load()))
			if err != nil {
				if ctx.Err() == nil {
					log.Warn("metadata: sweep of stored provider data failed", "error", err)
				}
				continue
			}
			if res.Refreshed+res.Deleted+res.Failed > 0 {
				log.Info("metadata: swept stored provider data", "refreshed", res.Refreshed, "deleted", res.Deleted, "failed", res.Failed)
			}
		}
	}()
	return func() { cancel(); <-done }
}
