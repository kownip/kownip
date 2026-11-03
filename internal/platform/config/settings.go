package config

import (
	"fmt"
	"os"
	"sort"
	"strconv"
	"strings"
	"time"
)

// SettingType is how a setting's value is read and edited.
type SettingType string

const (
	TypeInteger  SettingType = "integer"
	TypeString   SettingType = "string"
	TypeDuration SettingType = "duration"
	TypeEnum     SettingType = "enum"
	TypePath     SettingType = "path"
	TypeSecret   SettingType = "secret"
)

// Source names the layer an effective value came from.
type Source string

const (
	SourceStored  Source = "stored"
	SourceEnv     Source = "env"
	SourceDefault Source = "default"
)

// Setting describes one MOSS_* setting. The registry in Settings is the single
// list the settings API renders, so adding a setting there adds it to the
// screen without a client release.
type Setting struct {
	Key string
	// Name is the dotted registry key (admin.settings.<page>.<name>); the
	// settings API accepts it as an alias of Key, and the admin search finds
	// settings by it (search decision Q2).
	Name string
	// Label is the setting's short title and Page the admin settings page it
	// belongs to.
	Label string
	Page  string
	Type  SettingType
	// Default is the textual value used when neither a stored value nor the
	// environment supplies one. HasDefault is false for a default computed
	// from other settings (the database DSN and the transcode work dir).
	Default    string
	HasDefault bool
	Writable   bool
	// Min is the smallest accepted value of an integer setting.
	Min int
	// Options are the accepted values of an enum setting.
	Options     []string
	Description string
}

// SettingValue is one parsed setting value: Integer is set for TypeInteger,
// String for every other type.
type SettingValue struct {
	Integer int
	String  string
}

// Resolved is one setting with the value in effect and where it came from.
type Resolved struct {
	Setting
	Value  SettingValue
	Source Source
	// Set reports whether a secret is configured. It is meaningless for a
	// non-secret setting.
	Set bool
	// RestartRequired reports that the value in effect differs from the one the
	// running process uses, so the change applies only after a restart.
	RestartRequired bool
}

var settingsRegistry = []Setting{
	{
		Key: "MOSS_HTTP_ADDR", Name: "admin.settings.server.http_addr", Label: "Listen address", Page: "server", Type: TypeString, Default: "127.0.0.1:8080", HasDefault: true,
		Description: "The address the server listens on.",
	},
	{
		Key: "MOSS_DATA_DIR", Name: "admin.settings.server.data_dir", Label: "Data directory", Page: "server", Type: TypePath, Default: "data", HasDefault: true,
		Description: "The directory for the database, artwork and transcoded segments.",
	},
	{
		Key: "MOSS_DB_DRIVER", Name: "admin.settings.server.db_driver", Label: "Database driver", Page: "server", Type: TypeEnum, Default: "sqlite", HasDefault: true,
		Options:     []string{"sqlite", "postgres"},
		Description: "The database driver.",
	},
	{
		Key: "MOSS_DB_DSN", Name: "admin.settings.server.db_dsn", Label: "Database connection", Page: "server", Type: TypeString,
		Description: "The database connection string; defaults to <data dir>/moss.db for SQLite.",
	},
	{
		Key: "MOSS_LOG_LEVEL", Name: "admin.settings.server.log_level", Label: "Log level", Page: "server", Type: TypeEnum, Default: "info", HasDefault: true, Writable: true,
		Options:     []string{"debug", "info", "warn", "error"},
		Description: "The process log level.",
	},
	{
		Key: "MOSS_SEGMENT_DURATION_MS", Name: "admin.settings.transcode.segment_duration_ms", Label: "Segment length", Page: "transcode", Type: TypeInteger, Default: "0", HasDefault: true, Min: 0,
		Description: "The transcoded segment length in milliseconds; 0 uses vod's default.",
	},
	{
		Key: "MOSS_PLAYBACK_LINK_TTL", Name: "admin.settings.playback.link_ttl", Label: "Playback link lifetime", Page: "playback", Type: TypeDuration, Default: "6h", HasDefault: true, Writable: true,
		Description: "How long a signed playback link stays valid, as a duration such as 6h.",
	},
	{
		Key: "MOSS_FFMPEG_PATH", Name: "admin.settings.transcode.ffmpeg_path", Label: "ffmpeg binary", Page: "transcode", Type: TypePath, Default: "", HasDefault: true,
		Description: "The ffmpeg binary; empty disables transcoding.",
	},
	{
		Key: "MOSS_TRANSCODE_WORK_DIR", Name: "admin.settings.transcode.work_dir", Label: "Transcode work directory", Page: "transcode", Type: TypePath, Writable: true,
		Description: "Where vod keeps transcoded segments; defaults to <data dir>/transcode. vod owns the contents. Applies at the next restart.",
	},
	{
		Key: "MOSS_TRANSCODE_CACHE_BYTES", Name: "admin.settings.transcode.cache_bytes", Label: "Segment cache size", Page: "transcode", Type: TypeInteger, Default: "0", HasDefault: true, Min: 0,
		Description: "The finished-segment cache size in bytes; 0 uses vod's default.",
	},
	{
		Key: "MOSS_TRANSCODE_MAX_CONCURRENT", Name: "admin.settings.transcode.max_concurrent", Label: "Concurrent transcodes", Page: "transcode", Type: TypeInteger, Default: "0", HasDefault: true, Min: 0, Writable: true,
		Description: "Running ffmpeg processes; 0 means unlimited.",
	},
	{
		Key: "MOSS_TRANSCODE_MAX_STREAMS", Name: "admin.settings.transcode.max_streams", Label: "Transcoded viewers", Page: "transcode", Type: TypeInteger, Default: "0", HasDefault: true, Min: 0, Writable: true,
		Description: "Playback viewers admitted to transcoding; 0 means unlimited.",
	},
	{
		Key: "MOSS_JOB_CONCURRENCY", Name: "admin.settings.jobs.concurrency", Label: "Jobs at once", Page: "jobs", Type: TypeInteger, Default: "2", HasDefault: true, Min: 1, Writable: true,
		Description: "Jobs of one kind (scan, metadata) that run at once.",
	},
	{
		Key: "MOSS_JOB_LOG_ENTRIES", Name: "admin.settings.jobs.log_entries", Label: "Job log length", Page: "jobs", Type: TypeInteger, Default: "500", HasDefault: true, Min: 1, Writable: true,
		Description: "Log entries kept per job; the oldest are dropped.",
	},
	{
		Key: "MOSS_SESSION_TTL", Name: "admin.settings.accounts.session_ttl", Label: "Session idle lifetime", Page: "accounts", Type: TypeDuration, Default: "720h0m0s", HasDefault: true,
		Description: "How long a sign-in session lasts without activity; activity renews it.",
	},
	{
		Key: "MOSS_SESSION_MAX_AGE", Name: "admin.settings.accounts.session_max_age", Label: "Session maximum age", Page: "accounts", Type: TypeDuration, Default: "2160h0m0s", HasDefault: true,
		Description: "The longest a sign-in session lasts, counted from sign-in, however active.",
	},
	{
		Key: "MOSS_COOKIE_SECURE", Name: "admin.settings.accounts.cookie_secure", Label: "Secure sign-in cookie", Page: "accounts", Type: TypeEnum, Default: "false", HasDefault: true, Options: []string{"true", "false"},
		Description: "Whether the sign-in cookie is marked Secure; set true behind a TLS proxy.",
	},
	{
		Key: "MOSS_SIGNING_KEY", Name: "admin.settings.playback.signing_key", Label: "Playback signing key", Page: "playback", Type: TypeSecret,
		Description: "The HMAC key for signed playback links.",
	},
	{
		Key: "MOSS_SETUP_CODE", Name: "admin.settings.accounts.setup_code", Label: "First-run setup code", Page: "accounts", Type: TypeSecret,
		Description: "Presets the first-run setup code; otherwise moss logs a random one while no user exists.",
	},
	{
		Key: "MOSS_TMDB_API_KEY", Name: "admin.settings.metadata.tmdb_api_key", Label: "TMDB API key", Page: "metadata", Type: TypeSecret,
		Description: "The TMDB API key; metadata lookups are skipped without it.",
	},
	{
		Key: "MOSS_SEARCH_ONLINE_FOR_USERS", Name: "admin.settings.search.online_for_users", Label: "Online search for users", Page: "search",
		Type: TypeEnum, Default: "true", HasDefault: true, Writable: true, Options: []string{"true", "false"},
		Description: "Whether users who are not administrators may search the metadata providers online; administrators always may.",
	},
	{
		Key: "MOSS_SEARCH_ONLINE_PER_MINUTE", Name: "admin.settings.search.online_per_minute", Label: "Online searches per minute", Page: "search",
		Type: TypeInteger, Default: "10", HasDefault: true, Min: 0, Writable: true,
		Description: "Online searches one user may send to the providers per minute; cached answers do not count. 0 means no limit.",
	},
	{
		Key: "MOSS_SEARCH_METADATA_MAX_AGE", Name: "admin.settings.search.metadata_max_age", Label: "Provider data lifetime", Page: "search",
		Type: TypeDuration, Default: "3600h0m0s", HasDefault: true, Writable: true,
		Description: "How long stored provider metadata is kept before it is fetched again, or deleted when no library holds it. TMDB allows at most 6 months (4320h); longer values are capped.",
	},
	{
		Key: "MOSS_SEARCH_ALIAS_LANGUAGES", Name: "admin.settings.search.alias_languages", Label: "Searchable title languages", Page: "search",
		Type: TypeString, Default: "en", HasDefault: true, Writable: true,
		Description: "Comma-separated ISO 639-1 languages whose translated titles are searchable, besides each title's original language. Reindex search to apply it to existing titles.",
	},
	{
		Key: "MOSS_SEARCH_ALIAS_COUNTRIES", Name: "admin.settings.search.alias_countries", Label: "Searchable alternative-title countries", Page: "search",
		Type: TypeString, Default: "US", HasDefault: true, Writable: true,
		Description: "Comma-separated ISO 3166-1 countries whose alternative titles are searchable. Reindex search to apply it to existing titles.",
	},
}

// Settings returns every setting in display order. The caller may modify the
// returned slice without affecting the registry.
func Settings() []Setting {
	out := make([]Setting, len(settingsRegistry))
	for i, s := range settingsRegistry {
		s.Options = append([]string(nil), s.Options...)
		out[i] = s
	}
	return out
}

// LookupSetting returns the setting with key.
func LookupSetting(key string) (Setting, bool) {
	for _, s := range settingsRegistry {
		if s.Key == key || s.Name == key {
			return s, true
		}
	}
	return Setting{}, false
}

// Parse validates raw as the setting's type and returns the canonical value.
// It applies the same rules as Config.Validate for that key.
func (s Setting) Parse(raw string) (SettingValue, error) {
	switch s.Type {
	case TypeInteger:
		n, err := strconv.Atoi(raw)
		if err != nil {
			return SettingValue{}, fmt.Errorf("%s must be an integer", s.Key)
		}
		if n < s.Min {
			return SettingValue{}, fmt.Errorf("%s must be at least %d", s.Key, s.Min)
		}
		return SettingValue{Integer: n}, nil
	case TypeDuration:
		d, err := time.ParseDuration(raw)
		if err != nil {
			return SettingValue{}, fmt.Errorf("%s must be a duration such as 6h", s.Key)
		}
		if d < 0 {
			return SettingValue{}, fmt.Errorf("%s must not be negative", s.Key)
		}
		return SettingValue{String: d.String()}, nil
	case TypeEnum:
		for _, option := range s.Options {
			if raw == option {
				return SettingValue{String: raw}, nil
			}
		}
		return SettingValue{}, fmt.Errorf("%s must be one of %s", s.Key, strings.Join(s.Options, ", "))
	case TypeString, TypePath:
		return SettingValue{String: raw}, nil
	case TypeSecret:
		return SettingValue{}, fmt.Errorf("%s is not writable", s.Key)
	default:
		return SettingValue{}, fmt.Errorf("%s has an unknown type", s.Key)
	}
}

// Format returns the stored/JSON form of v.
func (s Setting) Format(v SettingValue) string {
	if s.Type == TypeInteger {
		return strconv.Itoa(v.Integer)
	}
	return v.String
}

// Resolve merges the three layers for every setting: a stored value beats the
// environment and the environment beats the default. cfg is the configuration
// Load built from the environment and defaults; stored holds the writable
// values set through the settings API. lookupEnv is os.LookupEnv when nil.
func Resolve(cfg Config, stored map[string]string, lookupEnv func(string) (string, bool)) ([]Resolved, error) {
	if lookupEnv == nil {
		lookupEnv = os.LookupEnv
	}
	out := make([]Resolved, 0, len(settingsRegistry))
	for _, s := range settingsRegistry {
		resolved := Resolved{Setting: s}
		if s.Type == TypeSecret {
			resolved.Set = secretConfigured(cfg, s.Key)
			resolved.Source = SourceDefault
			if envSet(s, lookupEnv) {
				resolved.Source = SourceEnv
			}
			out = append(out, resolved)
			continue
		}

		resolved.Value = configValue(cfg, s.Key)
		resolved.Source = SourceDefault
		if envSet(s, lookupEnv) {
			resolved.Source = SourceEnv
		}
		if s.Writable {
			if raw, ok := stored[s.Key]; ok {
				v, err := s.Parse(raw)
				if err != nil {
					return nil, fmt.Errorf("config: stored %s: %w", s.Key, err)
				}
				resolved.Value, resolved.Source = v, SourceStored
				normalizeValue(&resolved)
			}
		}
		out = append(out, resolved)
	}
	return out, nil
}

// ApplyStored returns cfg with every valid stored writable setting applied. An
// unknown key is ignored; an invalid value is an error, because the row was
// validated before it was stored and a bad one means the database was edited
// by hand.
func ApplyStored(cfg Config, stored map[string]string) (Config, error) {
	keys := make([]string, 0, len(stored))
	for key := range stored {
		keys = append(keys, key)
	}
	sort.Strings(keys)
	for _, key := range keys {
		s, ok := LookupSetting(key)
		if !ok || !s.Writable {
			continue
		}
		v, err := s.Parse(stored[key])
		if err != nil {
			return Config{}, fmt.Errorf("config: stored %s: %w", key, err)
		}
		switch key {
		case "MOSS_JOB_CONCURRENCY":
			cfg.JobConcurrency = v.Integer
		case "MOSS_SEARCH_ONLINE_FOR_USERS":
			cfg.SearchOnlineUsersDenied = v.String != "true"
		case "MOSS_SEARCH_ONLINE_PER_MINUTE":
			cfg.SearchOnlinePerMinute = v.Integer
		case "MOSS_SEARCH_ALIAS_LANGUAGES":
			cfg.SearchAliasLanguages = v.String
		case "MOSS_SEARCH_METADATA_MAX_AGE":
			cfg.TitleMetadataMaxAge, _ = time.ParseDuration(v.String) // Parse already checked it
		case "MOSS_SEARCH_ALIAS_COUNTRIES":
			cfg.SearchAliasCountries = v.String
		case "MOSS_JOB_LOG_ENTRIES":
			cfg.JobLogEntries = v.Integer
		case "MOSS_LOG_LEVEL":
			cfg.LogLevel = v.String
		case "MOSS_TRANSCODE_MAX_STREAMS":
			cfg.TranscodeMaxStreams = v.Integer
		case "MOSS_TRANSCODE_MAX_CONCURRENT":
			cfg.TranscodeMaxConcurrent = v.Integer
		case "MOSS_TRANSCODE_WORK_DIR":
			cfg.TranscodeWorkDir = v.String
		case "MOSS_PLAYBACK_LINK_TTL":
			d, _ := time.ParseDuration(v.String) // Parse already checked it
			if d == 0 {
				d = DefaultPlaybackLinkTTL
			}
			cfg.PlaybackLinkTTL = d
		}
	}
	return cfg, nil
}

// normalizeValue maps the zero duration to its effective value. Config treats
// a zero link TTL as "use the default", so the settings screen reports the
// value the process really uses.
func normalizeValue(r *Resolved) {
	if r.Key == "MOSS_PLAYBACK_LINK_TTL" && r.Value.String == "0s" {
		r.Value.String = DefaultPlaybackLinkTTL.String()
	}
}

// envSet reports whether the environment supplies this setting. An empty
// variable counts as unset, matching Load.
func envSet(s Setting, lookupEnv func(string) (string, bool)) bool {
	if value, ok := lookupEnv(s.Key); ok && value != "" {
		return true
	}
	if s.Type == TypeSecret {
		if value, ok := lookupEnv(s.Key + "_FILE"); ok && value != "" {
			return true
		}
	}
	return false
}

func secretConfigured(cfg Config, key string) bool {
	switch key {
	case "MOSS_SIGNING_KEY":
		return cfg.SigningKey.IsSet()
	case "MOSS_TMDB_API_KEY":
		return cfg.TMDBAPIKey.IsSet()
	case "MOSS_SETUP_CODE":
		return cfg.SetupCode.IsSet()
	default:
		return false
	}
}

// configValue returns the effective text value for a non-secret key.
func configValue(cfg Config, key string) SettingValue {
	switch key {
	case "MOSS_HTTP_ADDR":
		return SettingValue{String: cfg.HTTPAddr}
	case "MOSS_SEARCH_ONLINE_FOR_USERS":
		return SettingValue{String: strconv.FormatBool(!cfg.SearchOnlineUsersDenied)}
	case "MOSS_SEARCH_ONLINE_PER_MINUTE":
		return SettingValue{Integer: cfg.SearchOnlinePerMinute}
	case "MOSS_SEARCH_ALIAS_LANGUAGES":
		return SettingValue{String: cfg.SearchAliasLanguages}
	case "MOSS_SEARCH_METADATA_MAX_AGE":
		return SettingValue{String: cfg.TitleMetadataMaxAge.String()}
	case "MOSS_SEARCH_ALIAS_COUNTRIES":
		return SettingValue{String: cfg.SearchAliasCountries}
	case "MOSS_DATA_DIR":
		return SettingValue{String: cfg.DataDir}
	case "MOSS_DB_DRIVER":
		return SettingValue{String: cfg.DBDriver}
	case "MOSS_DB_DSN":
		return SettingValue{String: cfg.DBDSN}
	case "MOSS_LOG_LEVEL":
		return SettingValue{String: cfg.LogLevel}
	case "MOSS_SEGMENT_DURATION_MS":
		return SettingValue{Integer: int(cfg.SegmentDurationMS)}
	case "MOSS_PLAYBACK_LINK_TTL":
		if cfg.PlaybackLinkTTL == 0 {
			return SettingValue{String: DefaultPlaybackLinkTTL.String()}
		}
		return SettingValue{String: cfg.PlaybackLinkTTL.String()}
	case "MOSS_FFMPEG_PATH":
		return SettingValue{String: cfg.FFmpegPath}
	case "MOSS_TRANSCODE_WORK_DIR":
		return SettingValue{String: cfg.TranscodeWorkDir}
	case "MOSS_TRANSCODE_CACHE_BYTES":
		return SettingValue{Integer: int(cfg.TranscodeCacheBytes)}
	case "MOSS_TRANSCODE_MAX_CONCURRENT":
		return SettingValue{Integer: cfg.TranscodeMaxConcurrent}
	case "MOSS_TRANSCODE_MAX_STREAMS":
		return SettingValue{Integer: cfg.TranscodeMaxStreams}
	case "MOSS_JOB_CONCURRENCY":
		return SettingValue{Integer: cfg.JobConcurrency}
	case "MOSS_JOB_LOG_ENTRIES":
		return SettingValue{Integer: cfg.JobLogEntries}
	case "MOSS_SESSION_TTL":
		ttl := cfg.AuthSessionTTL
		if ttl == 0 {
			ttl = DefaultAuthSessionTTL
		}
		return SettingValue{String: ttl.String()}
	case "MOSS_SESSION_MAX_AGE":
		maxAge := cfg.AuthSessionMaxAge
		if maxAge == 0 {
			maxAge = DefaultAuthSessionMaxAge
		}
		return SettingValue{String: maxAge.String()}
	case "MOSS_COOKIE_SECURE":
		return SettingValue{String: strconv.FormatBool(cfg.CookieSecure)}
	default:
		return SettingValue{}
	}
}
