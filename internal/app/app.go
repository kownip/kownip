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
	"github.com/kownip/moss/internal/platform/jobs"
	"github.com/kownip/moss/internal/platform/metrics"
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
	Jobs   *jobs.Runner
	// Search is the in-app search index over the catalog; Online asks the
	// metadata providers for titles no library holds.
	Search   *search.Index
	Online   *search.Online
	Scans    *scan.Manager
	Metadata *metadata.Manager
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
	stopSweep     func()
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

	runner := jobs.NewRunner()
	runner.MaxRunningPerKind = cfg.JobConcurrency
	runner.MaxLogEntries = cfg.JobLogEntries
	runner.Logger = logger
	runner.OnFinish = recordJobs(registry)

	scanner := scan.New(store, engine)
	scanner.Logger = logger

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
	})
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

	searchPolicy := &atomic.Pointer[search.OnlinePolicy]{}
	searchPolicy.Store(&search.OnlinePolicy{UsersAllowed: !cfg.SearchOnlineUsersDenied, PerMinute: cfg.SearchOnlinePerMinute})
	online := search.NewOnline(searchIndex, store, onlineProviders([]metadata.Provider{provider}),
		func() search.OnlinePolicy { return *searchPolicy.Load() })

	scans := scan.NewManager(scanner, runner)

	// Periodic rescans only start scans; a metadata refresh stays manual.
	stopScheduler := scan.NewScheduler(store, scans, logger).Start(context.Background())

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
		Config:   cfg,
		Logger:   logger,
		DB:       database,
		Store:    store,
		Users:    userService,
		Access:   accessService,
		Engine:   engine,
		Jobs:     runner,
		Search:   searchIndex,
		Online:   online,
		Scans:    scans,
		Metadata: metadata.NewManager(svc, runner),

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

		ownsEngine:    ownsEngine,
		stopScheduler: stopScheduler,
		stopSampler:   stopSampler,
		stopSweep:     stopSweep,
	}
	a.playbackTTL.Store(int64(ttl))
	a.Settings = settings.NewService(envCfg, settingsStore, settingsApplier{
		runner:  runner,
		limiter: limit,
		level:   levelVar,
		ttl:     &a.playbackTTL,
		search:  searchIndex,
		policy:  searchPolicy,
		maxAge:  metadataMaxAge,

		thresholds: thresholds,
		defaults:   playbackDefaults,

		serverName:          serverName,
		libraryScanInterval: libraryScanInterval,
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
	search  *search.Index
	policy  *atomic.Pointer[search.OnlinePolicy]
	maxAge  *atomic.Int64

	thresholds *progress.Thresholds
	defaults   *selection.DefaultsHolder

	serverName          *atomic.Pointer[string]
	libraryScanInterval *atomic.Int64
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
	a.stopSweep()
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
