// Package config loads moss settings from MOSS_* environment variables.
package config

import (
	"errors"
	"fmt"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"time"

	"github.com/kownip/moss/internal/platform/secrets"
)

// DefaultTitleMetadataMaxAge is 150 days: provider data is fetched again
// well inside TMDB's 6-month cache limit even with a day between sweeps.
const DefaultTitleMetadataMaxAge = 3600 * time.Hour

// Config is the process configuration.
type Config struct {
	HTTPAddr string // MOSS_HTTP_ADDR, "127.0.0.1:8080": loopback only until accounts exist
	DataDir  string // MOSS_DATA_DIR, "data"
	// WebDir is the directory of the built web app (MOSS_WEB_DIR, empty for
	// none). When set, moss serves it at /app/; see internal/server/webapp.go.
	WebDir            string
	DBDriver          string // MOSS_DB_DRIVER, "sqlite" | "postgres"
	DBDSN             string // MOSS_DB_DSN; defaults to <DataDir>/moss.db for sqlite
	LogLevel          string // MOSS_LOG_LEVEL, "debug" | "info" | "warn" | "error"
	SegmentDurationMS uint64 // MOSS_SEGMENT_DURATION_MS, 0 means vod's default (4000)
	// FFmpegPath is the ffmpeg binary vod runs, MOSS_FFMPEG_PATH. Unset, it is
	// the ffmpeg found on PATH. Empty means transcoding is disabled and every
	// playback answer stays a remux.
	FFmpegPath string
	// TranscodeWorkDir is where vod keeps finished transcode segments,
	// MOSS_TRANSCODE_WORK_DIR; defaults to <DataDir>/transcode. vod owns the
	// directory completely (see vod's Transcoding docs).
	TranscodeWorkDir string
	// TranscodeCacheBytes caps the finished-segment cache,
	// MOSS_TRANSCODE_CACHE_BYTES. Zero means vod's default: min(4 GiB, a
	// quarter of the work directory's filesystem).
	TranscodeCacheBytes int64
	// TranscodeMaxConcurrent bounds running ffmpeg processes,
	// MOSS_TRANSCODE_MAX_CONCURRENT. Zero means unlimited.
	TranscodeMaxConcurrent int
	// TranscodeMaxStreams bounds the playback viewers moss admits to
	// transcoding, MOSS_TRANSCODE_MAX_STREAMS. It is separate from
	// TranscodeMaxConcurrent: viewers of one stream share one vod run. Zero
	// means unlimited.
	TranscodeMaxStreams int
	// JobConcurrency bounds jobs of one kind (scan and metadata are counted
	// separately) running at once, MOSS_JOB_CONCURRENCY. Further jobs wait in
	// FIFO order. It must be at least 1.
	JobConcurrency int
	// JobLogEntries caps the log entries kept per job, MOSS_JOB_LOG_ENTRIES.
	// The oldest entries are dropped once the cap is reached. It must be at
	// least 1.
	JobLogEntries int
	SigningKey    secrets.Secret // MOSS_SIGNING_KEY or MOSS_SIGNING_KEY_FILE, HMAC key for signed playback links
	SetupCode     secrets.Secret // MOSS_SETUP_CODE or MOSS_SETUP_CODE_FILE, presets the first-run setup code
	TMDBAPIKey    secrets.Secret // MOSS_TMDB_API_KEY or MOSS_TMDB_API_KEY_FILE; optional, metadata lookups are skipped without it
	// TMDBBaseURL overrides the TMDB API address (MOSS_TMDB_BASE_URL), for a
	// stand-in such as cmd/tmdb-stub; empty means the real API.
	TMDBBaseURL string

	// Search settings (writable at runtime; see settings.go). The zero
	// value allows online search for users, as the setting's default does.
	SearchOnlineUsersDenied bool
	SearchOnlinePerMinute   int
	SearchAliasLanguages    string
	SearchAliasCountries    string
	// TitleMetadataMaxAge is how long titles_metadata rows are kept before
	// they are fetched again or deleted (MOSS_SEARCH_METADATA_MAX_AGE).
	TitleMetadataMaxAge time.Duration
	// PlaybackLinkTTL is how long a signed /video link stays valid, MOSS_PLAYBACK_LINK_TTL
	// ("6h"). It must outlast a viewing session: segments reuse the same link. Zero means
	// DefaultPlaybackLinkTTL.
	PlaybackLinkTTL time.Duration
	// SessionIdle is how long a playback session may go without a request
	// before the streams report it idle, MOSS_SESSION_IDLE ("30s"). Zero means
	// DefaultSessionIdle.
	SessionIdle time.Duration
	// SessionDrop is how long a playback session may go without a request
	// before the streams stop listing it, MOSS_SESSION_DROP ("5m"). A later
	// request lists it again while its link is valid. Zero means
	// DefaultSessionDrop.
	SessionDrop time.Duration
	// AuthSessionTTL is how long a sign-in session lasts without activity,
	// MOSS_SESSION_TTL ("720h"); activity renews it. Zero means
	// DefaultAuthSessionTTL. It is unrelated to the playback SessionIdle and
	// SessionDrop settings.
	AuthSessionTTL time.Duration
	// AuthSessionMaxAge is the longest a sign-in session lasts, counted from
	// sign-in, MOSS_SESSION_MAX_AGE ("2160h"), however active. Zero means
	// DefaultAuthSessionMaxAge.
	AuthSessionMaxAge time.Duration
	// CookieSecure marks the sign-in cookie Secure, MOSS_COOKIE_SECURE
	// ("true"|"false", default false). Set it when a TLS proxy sits in front
	// of moss.
	CookieSecure bool

	// Playback defaults (writable at runtime). They apply when a playback
	// request leaves the choice open; a request's own preferences win.
	// SubtitleDefaultLanguage and AudioDefaultLanguage are ISO 639-1 codes or
	// "none". SubtitleDefaultMode is off, forced_only, foreign_only or always.
	SubtitleDefaultLanguage string // MOSS_SUBTITLE_DEFAULT_LANGUAGE
	SubtitleDefaultMode     string // MOSS_SUBTITLE_DEFAULT_MODE
	AudioDefaultLanguage    string // MOSS_AUDIO_DEFAULT_LANGUAGE
	// AudioUseDefaultTrack takes the file's default audio track when no
	// preferred language matches (MOSS_AUDIO_USE_DEFAULT_TRACK, default true).
	AudioUseDefaultTrack bool
	// ResumeMinPercent and ResumeMaxPercent are the resume minimum and the
	// watched threshold, in percent of the item's length
	// (MOSS_RESUME_MIN_PERCENT, default 0; MOSS_RESUME_MAX_PERCENT, default 90).
	ResumeMinPercent int
	ResumeMaxPercent int

	// ServerName is the name shown on the admin dashboard (MOSS_SERVER_NAME,
	// writable; empty for none).
	ServerName string
	// LibraryScanInterval is the scan interval a new library gets when its
	// create request names none: manual, 15m, 1h, 6h or 24h
	// (MOSS_LIBRARY_SCAN_INTERVAL, writable, default manual).
	LibraryScanInterval string
	// MetadataLanguage and MetadataCountry are the TMDB language (BCP 47) and
	// the country whose certification is used (MOSS_METADATA_LANGUAGE, default
	// en-US; MOSS_METADATA_COUNTRY, default US). They are read at start only.
	MetadataLanguage string
	MetadataCountry  string
}

// ScanIntervalSeconds returns the seconds a LibraryScanInterval option stands
// for. manual, and any value that is not a duration, is 0 (manual scans).
func ScanIntervalSeconds(option string) int {
	d, err := time.ParseDuration(option)
	if err != nil {
		return 0
	}
	return int(d / time.Second)
}

// DefaultPlaybackLinkTTL covers a long film plus pauses.
const DefaultPlaybackLinkTTL = 6 * time.Hour

// DefaultSessionIdle is the gap after which a playback session is idle. Players
// fetch a segment every few seconds, so 30 s without one means a stall.
const DefaultSessionIdle = 30 * time.Second

// DefaultSessionDrop is the gap after which a playback session is no longer
// listed. A paused player fetches nothing, so this must outlast a pause.
const DefaultSessionDrop = 5 * time.Minute

// DefaultAuthSessionTTL is the sign-in session lifetime, renewed by activity.
const DefaultAuthSessionTTL = 720 * time.Hour

// DefaultAuthSessionMaxAge is the hard cap on a sign-in session, counted from
// sign-in.
const DefaultAuthSessionMaxAge = 2160 * time.Hour

// DefaultJobConcurrency is how many scan jobs (and, separately, metadata
// refresh jobs) may run at once.
const DefaultJobConcurrency = 2

// DefaultJobLogEntries is how many log entries one job keeps before the oldest
// are dropped.
const DefaultJobLogEntries = 500

// Load reads the environment and applies defaults. Call Validate on the result.
func Load() (Config, error) {
	cfg := Config{
		HTTPAddr:             env("MOSS_HTTP_ADDR", "127.0.0.1:8080"),
		DataDir:              env("MOSS_DATA_DIR", "data"),
		WebDir:               env("MOSS_WEB_DIR", ""),
		DBDriver:             env("MOSS_DB_DRIVER", "sqlite"),
		DBDSN:                env("MOSS_DB_DSN", ""),
		LogLevel:             strings.ToLower(env("MOSS_LOG_LEVEL", "info")),
		FFmpegPath:           defaultFFmpeg(),
		TMDBBaseURL:          env("MOSS_TMDB_BASE_URL", ""),
		SearchAliasLanguages: env("MOSS_SEARCH_ALIAS_LANGUAGES", "en"),
		SearchAliasCountries: env("MOSS_SEARCH_ALIAS_COUNTRIES", "US"),
		JobConcurrency:       DefaultJobConcurrency,
		JobLogEntries:        DefaultJobLogEntries,

		SubtitleDefaultLanguage: env("MOSS_SUBTITLE_DEFAULT_LANGUAGE", "none"),
		SubtitleDefaultMode:     env("MOSS_SUBTITLE_DEFAULT_MODE", "off"),
		AudioDefaultLanguage:    env("MOSS_AUDIO_DEFAULT_LANGUAGE", "none"),
		AudioUseDefaultTrack:    true,
		ResumeMaxPercent:        90,

		ServerName:          env("MOSS_SERVER_NAME", ""),
		LibraryScanInterval: env("MOSS_LIBRARY_SCAN_INTERVAL", "manual"),
		MetadataLanguage:    env("MOSS_METADATA_LANGUAGE", "en-US"),
		MetadataCountry:     env("MOSS_METADATA_COUNTRY", "US"),
	}
	var err error
	if cfg.SigningKey, err = secretEnv("MOSS_SIGNING_KEY"); err != nil {
		return Config{}, err
	}
	if cfg.TMDBAPIKey, err = secretEnv("MOSS_TMDB_API_KEY"); err != nil {
		return Config{}, err
	}
	if cfg.SetupCode, err = secretEnv("MOSS_SETUP_CODE"); err != nil {
		return Config{}, err
	}
	if cfg.DBDSN == "" && cfg.DBDriver == "sqlite" {
		cfg.DBDSN = filepath.Join(cfg.DataDir, "moss.db")
	}
	cfg.PlaybackLinkTTL = DefaultPlaybackLinkTTL
	if raw := env("MOSS_PLAYBACK_LINK_TTL", ""); raw != "" {
		ttl, err := time.ParseDuration(raw)
		if err != nil {
			return Config{}, fmt.Errorf("config: MOSS_PLAYBACK_LINK_TTL %q: %w", raw, err)
		}
		cfg.PlaybackLinkTTL = ttl
	}
	cfg.SessionIdle = DefaultSessionIdle
	if raw := env("MOSS_SESSION_IDLE", ""); raw != "" {
		d, err := time.ParseDuration(raw)
		if err != nil {
			return Config{}, fmt.Errorf("config: MOSS_SESSION_IDLE %q: %w", raw, err)
		}
		cfg.SessionIdle = d
	}
	cfg.SessionDrop = DefaultSessionDrop
	if raw := env("MOSS_SESSION_DROP", ""); raw != "" {
		d, err := time.ParseDuration(raw)
		if err != nil {
			return Config{}, fmt.Errorf("config: MOSS_SESSION_DROP %q: %w", raw, err)
		}
		cfg.SessionDrop = d
	}
	cfg.AuthSessionTTL = DefaultAuthSessionTTL
	if raw := env("MOSS_SESSION_TTL", ""); raw != "" {
		d, err := time.ParseDuration(raw)
		if err != nil {
			return Config{}, fmt.Errorf("config: MOSS_SESSION_TTL %q: %w", raw, err)
		}
		cfg.AuthSessionTTL = d
	}
	cfg.AuthSessionMaxAge = DefaultAuthSessionMaxAge
	if raw := env("MOSS_SESSION_MAX_AGE", ""); raw != "" {
		d, err := time.ParseDuration(raw)
		if err != nil {
			return Config{}, fmt.Errorf("config: MOSS_SESSION_MAX_AGE %q: %w", raw, err)
		}
		cfg.AuthSessionMaxAge = d
	}
	if raw := env("MOSS_COOKIE_SECURE", ""); raw != "" {
		secure, err := strconv.ParseBool(raw)
		if err != nil {
			return Config{}, fmt.Errorf("config: MOSS_COOKIE_SECURE %q: %w", raw, err)
		}
		cfg.CookieSecure = secure
	}
	if raw := env("MOSS_SEGMENT_DURATION_MS", ""); raw != "" {
		ms, err := strconv.ParseUint(raw, 10, 64)
		if err != nil {
			return Config{}, fmt.Errorf("config: MOSS_SEGMENT_DURATION_MS %q: %w", raw, err)
		}
		cfg.SegmentDurationMS = ms
	}
	cfg.TranscodeWorkDir = env("MOSS_TRANSCODE_WORK_DIR", filepath.Join(cfg.DataDir, "transcode"))
	if raw := env("MOSS_TRANSCODE_CACHE_BYTES", ""); raw != "" {
		n, err := strconv.ParseInt(raw, 10, 64)
		if err != nil {
			return Config{}, fmt.Errorf("config: MOSS_TRANSCODE_CACHE_BYTES %q: %w", raw, err)
		}
		cfg.TranscodeCacheBytes = n
	}
	if raw := env("MOSS_TRANSCODE_MAX_CONCURRENT", ""); raw != "" {
		n, err := strconv.Atoi(raw)
		if err != nil {
			return Config{}, fmt.Errorf("config: MOSS_TRANSCODE_MAX_CONCURRENT %q: %w", raw, err)
		}
		cfg.TranscodeMaxConcurrent = n
	}
	if raw := env("MOSS_TRANSCODE_MAX_STREAMS", ""); raw != "" {
		n, err := strconv.Atoi(raw)
		if err != nil {
			return Config{}, fmt.Errorf("config: MOSS_TRANSCODE_MAX_STREAMS %q: %w", raw, err)
		}
		cfg.TranscodeMaxStreams = n
	}
	cfg.SearchOnlinePerMinute = 10
	cfg.TitleMetadataMaxAge = DefaultTitleMetadataMaxAge
	if raw := env("MOSS_SEARCH_METADATA_MAX_AGE", ""); raw != "" {
		d, err := time.ParseDuration(raw)
		if err != nil || d <= 0 {
			return Config{}, fmt.Errorf("config: MOSS_SEARCH_METADATA_MAX_AGE %q: must be a positive duration such as 3600h", raw)
		}
		cfg.TitleMetadataMaxAge = d
	}
	if raw := env("MOSS_SEARCH_ONLINE_FOR_USERS", ""); raw != "" {
		b, err := strconv.ParseBool(raw)
		if err != nil {
			return Config{}, fmt.Errorf("config: MOSS_SEARCH_ONLINE_FOR_USERS %q: %w", raw, err)
		}
		cfg.SearchOnlineUsersDenied = !b
	}
	if raw := env("MOSS_SEARCH_ONLINE_PER_MINUTE", ""); raw != "" {
		n, err := strconv.Atoi(raw)
		if err != nil || n < 0 {
			return Config{}, fmt.Errorf("config: MOSS_SEARCH_ONLINE_PER_MINUTE %q: must be a whole number, 0 or more", raw)
		}
		cfg.SearchOnlinePerMinute = n
	}
	if raw := env("MOSS_JOB_CONCURRENCY", ""); raw != "" {
		n, err := strconv.Atoi(raw)
		if err != nil {
			return Config{}, fmt.Errorf("config: MOSS_JOB_CONCURRENCY %q: %w", raw, err)
		}
		cfg.JobConcurrency = n
	}
	if raw := env("MOSS_JOB_LOG_ENTRIES", ""); raw != "" {
		n, err := strconv.Atoi(raw)
		if err != nil {
			return Config{}, fmt.Errorf("config: MOSS_JOB_LOG_ENTRIES %q: %w", raw, err)
		}
		cfg.JobLogEntries = n
	}
	if raw := env("MOSS_AUDIO_USE_DEFAULT_TRACK", ""); raw != "" {
		b, err := strconv.ParseBool(raw)
		if err != nil {
			return Config{}, fmt.Errorf("config: MOSS_AUDIO_USE_DEFAULT_TRACK %q: %w", raw, err)
		}
		cfg.AudioUseDefaultTrack = b
	}
	if err := loadCheckedSettings(&cfg); err != nil {
		return Config{}, err
	}
	return cfg, nil
}

// loadCheckedSettings reads the playback percentages and the enum settings from
// the environment, rejecting values the settings registry would refuse.
func loadCheckedSettings(cfg *Config) error {
	for _, key := range []string{"MOSS_SUBTITLE_DEFAULT_MODE", "MOSS_LIBRARY_SCAN_INTERVAL"} {
		raw := env(key, "")
		if raw == "" {
			continue
		}
		s, _ := LookupSetting(key)
		if _, err := s.Parse(raw); err != nil {
			return fmt.Errorf("config: %w", err)
		}
	}
	for _, key := range []string{"MOSS_RESUME_MIN_PERCENT", "MOSS_RESUME_MAX_PERCENT"} {
		raw := env(key, "")
		if raw == "" {
			continue
		}
		s, _ := LookupSetting(key)
		v, err := s.Parse(raw)
		if err != nil {
			return fmt.Errorf("config: %w", err)
		}
		if key == "MOSS_RESUME_MIN_PERCENT" {
			cfg.ResumeMinPercent = v.Integer
		} else {
			cfg.ResumeMaxPercent = v.Integer
		}
	}
	return nil
}

// Validate reports every invalid setting in one error.
func (c Config) Validate() error {
	var errs []error
	if c.PlaybackLinkTTL < 0 {
		errs = append(errs, errors.New("config: MOSS_PLAYBACK_LINK_TTL must not be negative"))
	}
	if c.SessionIdle < 0 {
		errs = append(errs, errors.New("config: MOSS_SESSION_IDLE must not be negative"))
	}
	if c.SessionDrop < 0 {
		errs = append(errs, errors.New("config: MOSS_SESSION_DROP must not be negative"))
	}
	if c.SessionIdle > 0 && c.SessionDrop > 0 && c.SessionDrop < c.SessionIdle {
		errs = append(errs, errors.New("config: MOSS_SESSION_DROP must not be shorter than MOSS_SESSION_IDLE"))
	}
	if c.AuthSessionTTL < 0 {
		errs = append(errs, errors.New("config: MOSS_SESSION_TTL must not be negative"))
	}
	if c.AuthSessionMaxAge < 0 {
		errs = append(errs, errors.New("config: MOSS_SESSION_MAX_AGE must not be negative"))
	}
	if c.AuthSessionTTL > 0 && c.AuthSessionMaxAge > 0 && c.AuthSessionMaxAge < c.AuthSessionTTL {
		errs = append(errs, errors.New("config: MOSS_SESSION_MAX_AGE must not be shorter than MOSS_SESSION_TTL"))
	}
	if c.TranscodeCacheBytes < 0 {
		errs = append(errs, errors.New("config: MOSS_TRANSCODE_CACHE_BYTES must not be negative"))
	}
	if c.TranscodeMaxConcurrent < 0 {
		errs = append(errs, errors.New("config: MOSS_TRANSCODE_MAX_CONCURRENT must not be negative"))
	}
	if c.TranscodeMaxStreams < 0 {
		errs = append(errs, errors.New("config: MOSS_TRANSCODE_MAX_STREAMS must not be negative"))
	}
	if c.JobConcurrency < 1 {
		errs = append(errs, errors.New("config: MOSS_JOB_CONCURRENCY must be at least 1"))
	}
	if c.JobLogEntries < 1 {
		errs = append(errs, errors.New("config: MOSS_JOB_LOG_ENTRIES must be at least 1"))
	}

	if c.HTTPAddr == "" {
		errs = append(errs, errors.New("config: MOSS_HTTP_ADDR is required"))
	} else if _, _, err := net.SplitHostPort(c.HTTPAddr); err != nil {
		errs = append(errs, fmt.Errorf("config: MOSS_HTTP_ADDR %q must be host:port: %w", c.HTTPAddr, err))
	}

	if c.DataDir == "" {
		errs = append(errs, errors.New("config: MOSS_DATA_DIR is required"))
	}
	if c.WebDir != "" {
		if err := checkWebDir(c.WebDir); err != nil {
			errs = append(errs, err)
		}
	}

	switch c.DBDriver {
	case "sqlite", "postgres":
	default:
		errs = append(errs, fmt.Errorf("config: MOSS_DB_DRIVER %q must be sqlite or postgres", c.DBDriver))
	}
	if c.DBDSN == "" {
		errs = append(errs, errors.New("config: MOSS_DB_DSN is required for "+c.DBDriver))
	}

	switch c.LogLevel {
	case "debug", "info", "warn", "error":
	default:
		errs = append(errs, fmt.Errorf("config: MOSS_LOG_LEVEL %q must be debug, info, warn or error", c.LogLevel))
	}

	if !c.SigningKey.IsSet() {
		errs = append(errs, errors.New("config: MOSS_SIGNING_KEY (or MOSS_SIGNING_KEY_FILE) is required"))
	}

	return errors.Join(errs...)
}

// secretEnv reads a secret from the variable key, or from the file named by
// key+"_FILE" (the convention for Docker and Kubernetes secrets, which keeps
// the value out of the process environment). Setting both is an error. A
// secret that is set in neither is the zero Secret. Errors name the variable or
// path, never the value.
func secretEnv(key string) (secrets.Secret, error) {
	value, fileKey := os.Getenv(key), key+"_FILE"
	path := os.Getenv(fileKey)
	switch {
	case value != "" && path != "":
		return secrets.Secret{}, fmt.Errorf("config: set %s or %s, not both", key, fileKey)
	case path != "":
		data, err := os.ReadFile(path)
		if err != nil {
			return secrets.Secret{}, fmt.Errorf("config: %s: %w", fileKey, err)
		}
		content := strings.TrimSpace(string(data))
		if content == "" {
			return secrets.Secret{}, fmt.Errorf("config: %s %q is empty", fileKey, path)
		}
		return secrets.New(content), nil
	default:
		return secrets.New(value), nil
	}
}

func env(key, fallback string) string {
	if v := os.Getenv(key); v != "" {
		return v
	}
	return fallback
}

// checkWebDir reports why dir cannot be the web app: it must be a directory
// holding the app's index.html.
func checkWebDir(dir string) error {
	info, err := os.Stat(dir)
	if err != nil {
		return fmt.Errorf("config: MOSS_WEB_DIR %q: %w", dir, err)
	}
	if !info.IsDir() {
		return fmt.Errorf("config: MOSS_WEB_DIR %q is not a directory", dir)
	}
	if _, err := os.Stat(filepath.Join(dir, "index.html")); err != nil {
		return fmt.Errorf("config: MOSS_WEB_DIR %q has no index.html: %w", dir, err)
	}
	return nil
}

// defaultFFmpeg is MOSS_FFMPEG_PATH when it is set (an empty value turns
// transcoding off on purpose), else the ffmpeg on PATH, else empty. Without it a
// file the client cannot decode is refused instead of converted.
func defaultFFmpeg() string {
	if v, ok := os.LookupEnv("MOSS_FFMPEG_PATH"); ok {
		return v
	}
	if p, err := exec.LookPath("ffmpeg"); err == nil {
		return p
	}
	return ""
}
