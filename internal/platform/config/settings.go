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
	// Advanced marks a setting a settings screen hides until the person asks
	// for advanced settings. Only the few an operator changes in normal use are
	// basic.
	Advanced bool
	// EmptyMeansDefault makes an empty value mean the default, so a value stored
	// or set before the empty choice was removed from Options still loads.
	EmptyMeansDefault bool
	// Min is the smallest accepted value of an integer setting. Max is the
	// largest, when it is above zero.
	Min int
	Max int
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
		Key: "MOSS_HTTP_ADDR", Advanced: true, Name: "admin.settings.server.http_addr", Label: "Listen address", Page: "server", Type: TypeString, Default: "127.0.0.1:8080", HasDefault: true,
		Description: "The address the server listens on.",
	},
	{
		Key: "MOSS_DATA_DIR", Advanced: true, Name: "admin.settings.server.data_dir", Label: "Data directory", Page: "server", Type: TypePath, Default: "data", HasDefault: true,
		Description: "The directory for the database, artwork and transcoded segments.",
	},
	{
		Key: "MOSS_WEB_DIR", Advanced: true, Name: "admin.settings.server.web_dir", Label: "Web app directory", Page: "server", Type: TypePath, Default: "", HasDefault: true,
		Description: "The built web app to serve at /app/. Empty serves no web app. Set at start-up only.",
	},
	{
		Key: "MOSS_DB_DRIVER", Advanced: true, Name: "admin.settings.server.db_driver", Label: "Database driver", Page: "server", Type: TypeEnum, Default: "sqlite", HasDefault: true,
		Options:     []string{"sqlite", "postgres"},
		Description: "The database driver.",
	},
	{
		Key: "MOSS_DB_DSN", Advanced: true, Name: "admin.settings.server.db_dsn", Label: "Database connection", Page: "server", Type: TypeString,
		Description: "The database connection string; defaults to <data dir>/moss.db for SQLite.",
	},
	{
		Key: "MOSS_LOG_LEVEL", Advanced: true, Name: "admin.settings.server.log_level", Label: "Log level", Page: "server", Type: TypeEnum, Default: "info", HasDefault: true, Writable: true,
		Options:     []string{"debug", "info", "warn", "error"},
		Description: "The process log level.",
	},
	{
		Key: "MOSS_SEGMENT_DURATION_MS", Advanced: true, Name: "admin.settings.transcode.segment_duration_ms", Label: "Segment length", Page: "transcode", Type: TypeInteger, Default: "0", HasDefault: true, Min: 0,
		Description: "The transcoded segment length in milliseconds; 0 uses vod's default.",
	},
	{
		Key: "MOSS_PLAYBACK_LINK_TTL", Advanced: true, Name: "admin.settings.playback.link_ttl", Label: "Playback link lifetime", Page: "playback", Type: TypeDuration, Default: "6h", HasDefault: true, Writable: true,
		Description: "How long a signed playback link stays valid, as a duration such as 6h.",
	},
	{
		Key: "MOSS_SUBTITLE_DEFAULT_LANGUAGE", Name: "admin.settings.playback.subtitle_default_language", Label: "Default subtitle language", Page: "playback", Type: TypeString, Default: "none", HasDefault: true, Writable: true,
		Description: "ISO 639-1 language for subtitles when a playback request does not choose; none for no language. A request's own languages win.",
	},
	{
		Key: "MOSS_SUBTITLE_DEFAULT_MODE", Name: "admin.settings.playback.subtitle_default_mode", Label: "Default subtitle mode", Page: "playback", Type: TypeEnum, Default: "off", HasDefault: true, Writable: true,
		Options:     []string{"off", "forced_only", "foreign_only", "always"},
		Description: "When subtitles show by default: off; forced_only for forced subtitles in the audio language; foreign_only when the audio is not in the subtitle language; always. A request's own subtitle_mode wins.",
	},
	{
		Key: "MOSS_AUDIO_DEFAULT_LANGUAGE", Name: "admin.settings.playback.audio_default_language", Label: "Default audio language", Page: "playback", Type: TypeString, Default: "none", HasDefault: true, Writable: true,
		Description: "ISO 639-1 language for audio when a playback request names none; none for no language. A request's own languages win.",
	},
	{
		Key: "MOSS_AUDIO_USE_DEFAULT_TRACK", Name: "admin.settings.playback.audio_use_default_track", Label: "Use the file's default audio track", Page: "playback", Type: TypeEnum, Default: "true", HasDefault: true, Writable: true, Options: []string{"true", "false"},
		Description: "When no preferred language matches, take the track the file marks as default (true) or the first audio track (false).",
	},
	{
		Key: "MOSS_RESUME_MIN_PERCENT", Name: "admin.settings.playback.resume_min_percent", Label: "Resume minimum", Page: "playback", Type: TypeInteger, Default: "0", HasDefault: true, Min: 0, Max: 100, Writable: true,
		Description: "A title resumes only when its saved position is at least this percent of its length; 0 resumes any position.",
	},
	{
		Key: "MOSS_RESUME_MAX_PERCENT", Name: "admin.settings.playback.resume_max_percent", Label: "Watched threshold", Page: "playback", Type: TypeInteger, Default: "90", HasDefault: true, Min: 1, Max: 100, Writable: true,
		Description: "A position at or above this percent of the length counts as watched.",
	},
	{
		Key: "MOSS_SERVER_NAME", Name: "admin.settings.server.name", Label: "Server name", Page: "server", Type: TypeString, Default: "", HasDefault: true, Writable: true,
		Description: "The name of this server, shown on the admin dashboard. Empty for no name.",
	},
	{
		Key: "MOSS_LIBRARY_SCAN_INTERVAL", Name: "admin.settings.libraries.default_scan_interval", Label: "Default scan interval for new libraries", Page: "libraries", Type: TypeEnum, Default: "manual", HasDefault: true, Writable: true,
		Options:     []string{"manual", "15m", "1h", "6h", "24h"},
		Description: "How often a new library is scanned automatically; manual means only when asked. Libraries that already exist keep their own interval.",
	},
	{
		Key: "MOSS_METADATA_LANGUAGE", Name: "admin.settings.metadata.language", Label: "Metadata language", Page: "metadata", Type: TypeString, Default: "en-US", HasDefault: true,
		Description: "The language TMDB titles and overviews are fetched in, as a BCP 47 tag such as en-US. Read at start; restart to change it.",
	},
	{
		Key: "MOSS_METADATA_COUNTRY", Name: "admin.settings.metadata.country", Label: "Metadata country", Page: "metadata", Type: TypeString, Default: "US", HasDefault: true,
		Description: "The ISO 3166-1 country whose content rating TMDB matches are shown with. Read at start; restart to change it.",
	},
	{
		Key: "MOSS_FFMPEG_PATH", Advanced: true, Name: "admin.settings.transcode.ffmpeg_path", Label: "ffmpeg binary", Page: "transcode", Type: TypePath, Default: "", HasDefault: true,
		Description: "The ffmpeg binary. Unset, moss uses the ffmpeg on PATH; set it empty to disable transcoding.",
	},
	{
		Key: "MOSS_TRANSCODE_WORK_DIR", Name: "admin.settings.transcode.work_dir", Label: "Transcode work directory", Page: "transcode", Type: TypePath, Writable: true,
		Description: "Where vod keeps transcoded segments; defaults to <data dir>/transcode. vod owns the contents. Applies at the next restart.",
	},
	{
		Key: "MOSS_TRANSCODE_CACHE_BYTES", Advanced: true, Name: "admin.settings.transcode.cache_bytes", Label: "Segment cache size", Page: "transcode", Type: TypeInteger, Default: "0", HasDefault: true, Min: 0,
		Description: "The finished-segment cache size in bytes; 0 uses vod's default.",
	},
	{
		Key: "MOSS_TRANSCODE_MAX_CONCURRENT", Advanced: true, Name: "admin.settings.transcode.max_concurrent", Label: "Concurrent transcodes", Page: "transcode", Type: TypeInteger, Default: "0", HasDefault: true, Min: 0, Writable: true,
		Description: "Running ffmpeg processes; 0 means unlimited.",
	},
	{
		Key: "MOSS_HWACCEL", Name: "admin.settings.transcode.hwaccel", Label: "Hardware encoding", Page: "transcode", Type: TypeEnum, Default: "none", HasDefault: true, Writable: true,
		Options:     []string{"none", "smart", "videotoolbox", "qsv", "vaapi", "nvenc", "amf", "rkmpp", "v4l2m2m"},
		Description: "The GPU backend streams are encoded with; none turns hardware encoding off. KOW offers the backends vod's startup probe found usable (nvenc, amf, rkmpp and v4l2m2m are experimental). smart, which picks one by itself, is still accepted. Applies to streams that start afterwards.",
	},
	{
		Key: "MOSS_HWACCEL_DEVICE", Advanced: true, Name: "admin.settings.transcode.hwaccel_device", Label: "Hardware device", Page: "transcode", Type: TypeString, Default: "", HasDefault: true, Writable: true,
		Description: "The render node or GPU index, for example /dev/dri/renderD128; empty picks one. A new device is probed again in the background, and applies to streams that start afterwards.",
	},
	{
		Key: "MOSS_HWACCEL_DECODE", Advanced: true, Name: "admin.settings.transcode.hwaccel_decode", Label: "Hardware decode", Page: "transcode", Type: TypeEnum, Default: "off", HasDefault: true, Writable: true, EmptyMeansDefault: true,
		Options:     []string{"on", "off"},
		Description: "Decode and scale on the GPU as well as encode. Only VideoToolbox does this today. Applies to streams that start afterwards.",
	},
	{
		Key: "MOSS_HWACCEL_MAX_SESSIONS", Advanced: true, Name: "admin.settings.transcode.hwaccel_max_sessions", Label: "Hardware sessions", Page: "transcode", Type: TypeInteger, Default: "0", HasDefault: true, Min: 0, Writable: true,
		Description: "Concurrent hardware encodes before vod falls back to software; 0 means no limit. Applies to streams that start afterwards.",
	},
	{
		Key: "MOSS_HWACCEL_PREFER", Advanced: true, Name: "admin.settings.transcode.hwaccel_prefer", Label: "Prefer hardware", Page: "transcode", Type: TypeEnum, Default: "efficiency", HasDefault: true, Writable: true, EmptyMeansDefault: true,
		Options:     []string{"efficiency", "speed"},
		Description: "efficiency prefers hardware to save CPU; speed prefers whichever encodes fastest. Applies to streams that start afterwards.",
	},
	{
		Key: "MOSS_TRANSCODE_MAX_STREAMS", Name: "admin.settings.transcode.max_streams", Label: "Transcoded viewers", Page: "transcode", Type: TypeInteger, Default: "0", HasDefault: true, Min: 0, Writable: true,
		Description: "Playback viewers admitted to transcoding; 0 means unlimited.",
	},
	{
		Key: "MOSS_TASK_WORKERS", Name: "admin.settings.jobs.workers", Label: "Task workers", Page: "jobs", Type: TypeInteger, Default: "0", HasDefault: true, Min: 0, Writable: true,
		Description: "Background tasks (scan, probe, metadata) that run at once in total; 0 picks max(4, CPU cores).",
	},
	{
		Key: "MOSS_TASK_DISK_SLOTS", Name: "admin.settings.jobs.disk_slots", Label: "Disk tasks at once", Page: "jobs", Type: TypeInteger, Default: "0", HasDefault: true, Min: 0, Writable: true,
		Description: "Background tasks that read files (walk, probe) at once; 0 means 4.",
	},
	{
		Key: "MOSS_TASK_CPU_SLOTS", Advanced: true, Name: "admin.settings.jobs.cpu_slots", Label: "CPU tasks at once", Page: "jobs", Type: TypeInteger, Default: "0", HasDefault: true, Min: 0, Writable: true,
		Description: "CPU-heavy background tasks at once; 0 picks max(1, CPU cores / 2).",
	},
	{
		Key: "MOSS_TASK_TMDB_SLOTS", Advanced: true, Name: "admin.settings.jobs.tmdb_slots", Label: "Metadata lookups at once", Page: "jobs", Type: TypeInteger, Default: "0", HasDefault: true, Min: 0, Writable: true,
		Description: "Background tasks that call the metadata provider at once; 0 means 1.",
	},
	{
		Key: "MOSS_TASK_AGE_AFTER", Advanced: true, Name: "admin.settings.jobs.age_after", Label: "Background task aging", Page: "jobs", Type: TypeDuration, Default: "6h0m0s", HasDefault: true, Writable: true,
		Description: "How long a background task may wait before it is ordered like normal work, so maintenance cannot starve. 0 means 6h.",
	},
	{
		Key: "MOSS_JOB_KEEP", Advanced: true, Name: "admin.settings.jobs.keep", Label: "Finished jobs kept", Page: "jobs", Type: TypeInteger, Default: "200", HasDefault: true, Min: 1, Writable: true,
		Description: "Newest finished jobs kept in the job history; older ones are deleted with their log.",
	},
	{
		Key: "MOSS_JOB_MAX_AGE", Advanced: true, Name: "admin.settings.jobs.max_age", Label: "Job history age", Page: "jobs", Type: TypeDuration, Default: "720h0m0s", HasDefault: true, Writable: true,
		Description: "A finished job older than this is deleted with its log. 0 means 720h.",
	},
	{
		Key: "MOSS_JOB_LOG_MAX_AGE", Advanced: true, Name: "admin.settings.jobs.log_max_age", Label: "Job log age", Page: "jobs", Type: TypeDuration, Default: "168h0m0s", HasDefault: true, Writable: true,
		Description: "Job log lines older than this are deleted, and never outlive the job history age. 0 means 168h.",
	},
	{
		Key: "MOSS_TMDB_RATE", Advanced: true, Name: "admin.settings.metadata.tmdb_rate", Label: "TMDB requests per second", Page: "metadata", Type: TypeInteger, Default: "40", HasDefault: true, Min: 1, Writable: true,
		Description: "Requests per second moss sends to TMDB, for searches and background lookups together.",
	},
	{
		Key: "MOSS_TMDB_BURST", Advanced: true, Name: "admin.settings.metadata.tmdb_burst", Label: "TMDB request burst", Page: "metadata", Type: TypeInteger, Default: "40", HasDefault: true, Min: 1, Writable: true,
		Description: "Requests that may go to TMDB at once before the rate limit holds them back.",
	},
	{
		Key: "MOSS_TMDB_TASK_SHARE", Advanced: true, Name: "admin.settings.metadata.tmdb_task_share", Label: "TMDB share for background work", Page: "metadata", Type: TypeInteger, Default: "80", HasDefault: true, Min: 1, Max: 100, Writable: true,
		Description: "Percent of the TMDB rate background lookups may use; the rest stays free for searches.",
	},
	{
		Key: "MOSS_SESSION_TTL", Advanced: true, Name: "admin.settings.accounts.session_ttl", Label: "Session idle lifetime", Page: "accounts", Type: TypeDuration, Default: "720h0m0s", HasDefault: true,
		Description: "How long a sign-in session lasts without activity; activity renews it.",
	},
	{
		Key: "MOSS_SESSION_MAX_AGE", Advanced: true, Name: "admin.settings.accounts.session_max_age", Label: "Session maximum age", Page: "accounts", Type: TypeDuration, Default: "2160h0m0s", HasDefault: true,
		Description: "The longest a sign-in session lasts, counted from sign-in, however active.",
	},
	{
		Key: "MOSS_COOKIE_SECURE", Advanced: true, Name: "admin.settings.accounts.cookie_secure", Label: "Secure sign-in cookie", Page: "accounts", Type: TypeEnum, Default: "false", HasDefault: true, Options: []string{"true", "false"},
		Description: "Whether the sign-in cookie is marked Secure; set true behind a TLS proxy.",
	},
	{
		Key: "MOSS_SIGNING_KEY", Advanced: true, Name: "admin.settings.playback.signing_key", Label: "Playback signing key", Page: "playback", Type: TypeSecret,
		Description: "The HMAC key for signed playback links.",
	},
	{
		Key: "MOSS_SETUP_CODE", Advanced: true, Name: "admin.settings.accounts.setup_code", Label: "First-run setup code", Page: "accounts", Type: TypeSecret,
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
		if s.Max > 0 && n > s.Max {
			return SettingValue{}, fmt.Errorf("%s must be at most %d", s.Key, s.Max)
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
		if raw == "" && s.EmptyMeansDefault {
			raw = s.Default
		}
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
		case "MOSS_LOG_LEVEL":
			cfg.LogLevel = v.String
		case "MOSS_TRANSCODE_MAX_STREAMS":
			cfg.TranscodeMaxStreams = v.Integer
		case "MOSS_JOB_KEEP":
			cfg.JobKeep = v.Integer
		case "MOSS_JOB_MAX_AGE":
			cfg.JobMaxAge, _ = time.ParseDuration(v.String) // Parse already checked it
		case "MOSS_JOB_LOG_MAX_AGE":
			cfg.JobLogMaxAge, _ = time.ParseDuration(v.String)
		case "MOSS_TMDB_RATE":
			cfg.TMDBRate = v.Integer
		case "MOSS_TMDB_BURST":
			cfg.TMDBBurst = v.Integer
		case "MOSS_TMDB_TASK_SHARE":
			cfg.TMDBTaskShare = v.Integer
		case "MOSS_TASK_WORKERS":
			cfg.TaskWorkers = v.Integer
		case "MOSS_TASK_DISK_SLOTS":
			cfg.TaskDiskSlots = v.Integer
		case "MOSS_TASK_CPU_SLOTS":
			cfg.TaskCPUSlots = v.Integer
		case "MOSS_TASK_TMDB_SLOTS":
			cfg.TaskTMDBSlots = v.Integer
		case "MOSS_TASK_AGE_AFTER":
			d, _ := time.ParseDuration(v.String) // Parse already checked it
			if d == 0 {
				d = DefaultTaskAgeAfter
			}
			cfg.TaskAgeAfter = d
		case "MOSS_TRANSCODE_MAX_CONCURRENT":
			cfg.TranscodeMaxConcurrent = v.Integer
		case "MOSS_TRANSCODE_WORK_DIR":
			cfg.TranscodeWorkDir = v.String
		case "MOSS_HWACCEL":
			cfg.HWAccel = v.String
		case "MOSS_HWACCEL_DEVICE":
			cfg.HWAccelDevice = v.String
		case "MOSS_HWACCEL_DECODE":
			cfg.HWAccelDecode = v.String
		case "MOSS_HWACCEL_MAX_SESSIONS":
			cfg.HWAccelMaxSessions = v.Integer
		case "MOSS_HWACCEL_PREFER":
			cfg.HWAccelPrefer = v.String
		case "MOSS_PLAYBACK_LINK_TTL":
			d, _ := time.ParseDuration(v.String) // Parse already checked it
			if d == 0 {
				d = DefaultPlaybackLinkTTL
			}
			cfg.PlaybackLinkTTL = d
		case "MOSS_SUBTITLE_DEFAULT_LANGUAGE":
			cfg.SubtitleDefaultLanguage = v.String
		case "MOSS_SUBTITLE_DEFAULT_MODE":
			cfg.SubtitleDefaultMode = v.String
		case "MOSS_AUDIO_DEFAULT_LANGUAGE":
			cfg.AudioDefaultLanguage = v.String
		case "MOSS_AUDIO_USE_DEFAULT_TRACK":
			cfg.AudioUseDefaultTrack = v.String == "true"
		case "MOSS_RESUME_MIN_PERCENT":
			cfg.ResumeMinPercent = v.Integer
		case "MOSS_RESUME_MAX_PERCENT":
			cfg.ResumeMaxPercent = v.Integer
		case "MOSS_SERVER_NAME":
			cfg.ServerName = v.String
		case "MOSS_LIBRARY_SCAN_INTERVAL":
			cfg.LibraryScanInterval = v.String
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
	case "MOSS_WEB_DIR":
		return SettingValue{String: cfg.WebDir}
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
	case "MOSS_HWACCEL":
		if cfg.HWAccel == "" {
			return SettingValue{String: "none"}
		}
		return SettingValue{String: cfg.HWAccel}
	case "MOSS_HWACCEL_DEVICE":
		return SettingValue{String: cfg.HWAccelDevice}
	case "MOSS_HWACCEL_DECODE":
		return SettingValue{String: cfg.HWAccelDecode}
	case "MOSS_HWACCEL_MAX_SESSIONS":
		return SettingValue{Integer: cfg.HWAccelMaxSessions}
	case "MOSS_HWACCEL_PREFER":
		return SettingValue{String: cfg.HWAccelPrefer}
	case "MOSS_TRANSCODE_CACHE_BYTES":
		return SettingValue{Integer: int(cfg.TranscodeCacheBytes)}
	case "MOSS_TRANSCODE_MAX_CONCURRENT":
		return SettingValue{Integer: cfg.TranscodeMaxConcurrent}
	case "MOSS_TRANSCODE_MAX_STREAMS":
		return SettingValue{Integer: cfg.TranscodeMaxStreams}
	case "MOSS_JOB_KEEP":
		keep, _, _ := cfg.JobRetention()
		return SettingValue{Integer: keep}
	case "MOSS_JOB_MAX_AGE":
		_, maxAge, _ := cfg.JobRetention()
		return SettingValue{String: maxAge.String()}
	case "MOSS_JOB_LOG_MAX_AGE":
		_, _, logAge := cfg.JobRetention()
		if cfg.JobLogMaxAge > 0 {
			logAge = cfg.JobLogMaxAge // show what was set; JobRetention applies the cap
		}
		return SettingValue{String: logAge.String()}
	case "MOSS_TMDB_RATE":
		rate, _, _ := cfg.TMDBLimits()
		return SettingValue{Integer: int(rate)}
	case "MOSS_TMDB_BURST":
		_, burst, _ := cfg.TMDBLimits()
		return SettingValue{Integer: burst}
	case "MOSS_TMDB_TASK_SHARE":
		_, _, share := cfg.TMDBLimits()
		return SettingValue{Integer: int(share*100 + 0.5)}
	case "MOSS_TASK_WORKERS":
		return SettingValue{Integer: cfg.TaskWorkers}
	case "MOSS_TASK_DISK_SLOTS":
		return SettingValue{Integer: cfg.TaskDiskSlots}
	case "MOSS_TASK_CPU_SLOTS":
		return SettingValue{Integer: cfg.TaskCPUSlots}
	case "MOSS_TASK_TMDB_SLOTS":
		return SettingValue{Integer: cfg.TaskTMDBSlots}
	case "MOSS_TASK_AGE_AFTER":
		d := cfg.TaskAgeAfter
		if d == 0 {
			d = DefaultTaskAgeAfter
		}
		return SettingValue{String: d.String()}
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
	case "MOSS_SUBTITLE_DEFAULT_LANGUAGE":
		return SettingValue{String: cfg.SubtitleDefaultLanguage}
	case "MOSS_SUBTITLE_DEFAULT_MODE":
		return SettingValue{String: cfg.SubtitleDefaultMode}
	case "MOSS_AUDIO_DEFAULT_LANGUAGE":
		return SettingValue{String: cfg.AudioDefaultLanguage}
	case "MOSS_AUDIO_USE_DEFAULT_TRACK":
		return SettingValue{String: strconv.FormatBool(cfg.AudioUseDefaultTrack)}
	case "MOSS_RESUME_MIN_PERCENT":
		return SettingValue{Integer: cfg.ResumeMinPercent}
	case "MOSS_RESUME_MAX_PERCENT":
		return SettingValue{Integer: cfg.ResumeMaxPercent}
	case "MOSS_SERVER_NAME":
		return SettingValue{String: cfg.ServerName}
	case "MOSS_LIBRARY_SCAN_INTERVAL":
		return SettingValue{String: cfg.LibraryScanInterval}
	case "MOSS_METADATA_LANGUAGE":
		return SettingValue{String: cfg.MetadataLanguage}
	case "MOSS_METADATA_COUNTRY":
		return SettingValue{String: cfg.MetadataCountry}
	default:
		return SettingValue{}
	}
}
