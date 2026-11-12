package config

import (
	"slices"
	"testing"
	"time"
)

func TestSettingsRegistryCoversConfig(t *testing.T) {
	want := []string{
		"MOSS_HTTP_ADDR", "MOSS_DATA_DIR", "MOSS_WEB_DIR", "MOSS_DB_DRIVER", "MOSS_DB_DSN",
		"MOSS_LOG_LEVEL", "MOSS_SEGMENT_DURATION_MS", "MOSS_PLAYBACK_LINK_TTL",
		"MOSS_SUBTITLE_DEFAULT_LANGUAGE", "MOSS_SUBTITLE_DEFAULT_MODE", "MOSS_AUDIO_DEFAULT_LANGUAGE",
		"MOSS_AUDIO_USE_DEFAULT_TRACK", "MOSS_RESUME_MIN_PERCENT", "MOSS_RESUME_MAX_PERCENT",
		"MOSS_SERVER_NAME", "MOSS_LIBRARY_SCAN_INTERVAL", "MOSS_METADATA_LANGUAGE", "MOSS_METADATA_COUNTRY",
		"MOSS_FFMPEG_PATH", "MOSS_TRANSCODE_WORK_DIR", "MOSS_TRANSCODE_CACHE_BYTES",
		"MOSS_TRANSCODE_MAX_CONCURRENT",
		"MOSS_HWACCEL", "MOSS_HWACCEL_DEVICE", "MOSS_HWACCEL_DECODE", "MOSS_HWACCEL_MAX_SESSIONS", "MOSS_HWACCEL_PREFER", "MOSS_TRANSCODE_MAX_STREAMS",
		"MOSS_TASK_WORKERS", "MOSS_TASK_DISK_SLOTS", "MOSS_TASK_CPU_SLOTS", "MOSS_TASK_TMDB_SLOTS",
		"MOSS_TASK_AGE_AFTER", "MOSS_JOB_KEEP", "MOSS_JOB_MAX_AGE", "MOSS_JOB_LOG_MAX_AGE",
		"MOSS_TMDB_RATE", "MOSS_TMDB_BURST", "MOSS_TMDB_TASK_SHARE",
		"MOSS_SESSION_TTL", "MOSS_SESSION_MAX_AGE", "MOSS_COOKIE_SECURE",
		"MOSS_SIGNING_KEY", "MOSS_SETUP_CODE", "MOSS_TMDB_API_KEY",
		"MOSS_SEARCH_ONLINE_FOR_USERS", "MOSS_SEARCH_ONLINE_PER_MINUTE",
		"MOSS_SEARCH_METADATA_MAX_AGE", "MOSS_SEARCH_ALIAS_LANGUAGES", "MOSS_SEARCH_ALIAS_COUNTRIES",
	}
	got := Settings()
	if len(got) != len(want) {
		t.Fatalf("got %d settings, want %d", len(got), len(want))
	}
	writable := map[string]bool{}
	for i, s := range got {
		if s.Key != want[i] {
			t.Errorf("settings[%d] = %s, want %s", i, s.Key, want[i])
		}
		if s.Description == "" {
			t.Errorf("%s has no description", s.Key)
		}
		if s.Writable {
			writable[s.Key] = true
		}
	}
	for _, key := range []string{
		"MOSS_LOG_LEVEL",
		"MOSS_TRANSCODE_MAX_STREAMS", "MOSS_TRANSCODE_MAX_CONCURRENT",
		"MOSS_PLAYBACK_LINK_TTL",
		"MOSS_TASK_WORKERS", "MOSS_TASK_DISK_SLOTS", "MOSS_TASK_CPU_SLOTS", "MOSS_TASK_TMDB_SLOTS",
		"MOSS_TASK_AGE_AFTER", "MOSS_JOB_KEEP", "MOSS_JOB_MAX_AGE", "MOSS_JOB_LOG_MAX_AGE",
		"MOSS_TMDB_RATE", "MOSS_TMDB_BURST", "MOSS_TMDB_TASK_SHARE",
	} {
		if !writable[key] {
			t.Errorf("%s should be writable", key)
		}
	}
}

func TestParseSetting(t *testing.T) {
	tests := []struct {
		key     string
		raw     string
		want    SettingValue
		wantErr bool
	}{
		{key: "MOSS_TASK_WORKERS", raw: "0", want: SettingValue{Integer: 0}},
		{key: "MOSS_TASK_DISK_SLOTS", raw: "8", want: SettingValue{Integer: 8}},
		{key: "MOSS_TASK_TMDB_SLOTS", raw: "-1", wantErr: true},
		{key: "MOSS_TASK_AGE_AFTER", raw: "12h", want: SettingValue{String: "12h0m0s"}},
		{key: "MOSS_TASK_AGE_AFTER", raw: "-1h", wantErr: true},
		{key: "MOSS_TRANSCODE_MAX_STREAMS", raw: "0", want: SettingValue{Integer: 0}},
		{key: "MOSS_TRANSCODE_MAX_STREAMS", raw: "-1", wantErr: true},
		{key: "MOSS_LOG_LEVEL", raw: "debug", want: SettingValue{String: "debug"}},
		{key: "MOSS_LOG_LEVEL", raw: "verbose", wantErr: true},
		{key: "MOSS_PLAYBACK_LINK_TTL", raw: "90m", want: SettingValue{String: "1h30m0s"}},
		{key: "MOSS_PLAYBACK_LINK_TTL", raw: "long", wantErr: true},
		{key: "MOSS_PLAYBACK_LINK_TTL", raw: "-1h", wantErr: true},
	}
	for _, tt := range tests {
		s, ok := LookupSetting(tt.key)
		if !ok {
			t.Fatalf("%s is not registered", tt.key)
		}
		got, err := s.Parse(tt.raw)
		if (err != nil) != tt.wantErr {
			t.Errorf("%s %q: err = %v, wantErr %v", tt.key, tt.raw, err, tt.wantErr)
			continue
		}
		if !tt.wantErr && got != tt.want {
			t.Errorf("%s %q = %+v, want %+v", tt.key, tt.raw, got, tt.want)
		}
	}
}

func TestResolvePrecedence(t *testing.T) {
	cfg := Config{
		HTTPAddr:            "127.0.0.1:8080",
		DataDir:             "data",
		DBDriver:            "sqlite",
		DBDSN:               "data/moss.db",
		LogLevel:            "info",
		TranscodeMaxStreams: 2,
	}
	env := map[string]string{
		"MOSS_TRANSCODE_MAX_STREAMS": "4",
	}
	stored := map[string]string{
		"MOSS_TRANSCODE_MAX_STREAMS": "3",
		"MOSS_LOG_LEVEL":             "debug",
	}
	resolved, err := Resolve(cfg, stored, func(key string) (string, bool) {
		v, ok := env[key]
		return v, ok
	})
	if err != nil {
		t.Fatal(err)
	}
	byKey := map[string]Resolved{}
	for _, r := range resolved {
		byKey[r.Key] = r
	}

	if got := byKey["MOSS_TRANSCODE_MAX_STREAMS"]; got.Source != SourceStored || got.Value.Integer != 3 {
		t.Errorf("stored max streams = %+v, want stored 3", got)
	}
	if got := byKey["MOSS_LOG_LEVEL"]; got.Source != SourceStored || got.Value.String != "debug" {
		t.Errorf("stored log level = %+v, want stored debug", got)
	}
	if got := byKey["MOSS_PLAYBACK_LINK_TTL"]; got.Source != SourceDefault || got.Value.String != "6h0m0s" {
		t.Errorf("default ttl = %+v, want default 6h0m0s", got)
	}
	if !byKey["MOSS_FFMPEG_PATH"].HasDefault {
		t.Error("ffmpeg path should carry an empty default")
	}
	if byKey["MOSS_DB_DSN"].HasDefault {
		t.Error("a computed default should be absent")
	}
}

func TestResolveEnvSource(t *testing.T) {
	cfg := Config{
		DataDir:             "data",
		DBDriver:            "sqlite",
		DBDSN:               "data/moss.db",
		LogLevel:            "warn",
		TranscodeMaxStreams: 4,
	}
	resolved, err := Resolve(cfg, nil, func(key string) (string, bool) {
		switch key {
		case "MOSS_TRANSCODE_MAX_STREAMS":
			return "4", true
		case "MOSS_LOG_LEVEL":
			return "warn", true
		default:
			return "", false
		}
	})
	if err != nil {
		t.Fatal(err)
	}
	for _, r := range resolved {
		if r.Key == "MOSS_TRANSCODE_MAX_STREAMS" {
			if r.Source != SourceEnv || r.Value.Integer != 4 {
				t.Errorf("max streams = %+v, want env 4", r)
			}
		}
	}
}

func TestApplyStored(t *testing.T) {
	cfg := Config{
		LogLevel:               "info",
		TranscodeMaxStreams:    0,
		TranscodeMaxConcurrent: 0,
		PlaybackLinkTTL:        6 * time.Hour,
	}
	got, err := ApplyStored(cfg, map[string]string{
		"MOSS_LOG_LEVEL":                "error",
		"MOSS_TRANSCODE_MAX_STREAMS":    "7",
		"MOSS_TRANSCODE_MAX_CONCURRENT": "9",
		"MOSS_PLAYBACK_LINK_TTL":        "30m",
		"MOSS_TRANSCODE_WORK_DIR":       "/srv/moss/transcode",
		"MOSS_HTTP_ADDR":                "ignored:1234",
	})
	if err != nil {
		t.Fatal(err)
	}
	if got.LogLevel != "error" {
		t.Errorf("log level = %q, want error", got.LogLevel)
	}
	if got.TranscodeMaxStreams != 7 || got.TranscodeMaxConcurrent != 9 {
		t.Errorf("transcode settings = %+v", got)
	}
	if got.PlaybackLinkTTL != 30*time.Minute {
		t.Errorf("ttl = %v, want 30m", got.PlaybackLinkTTL)
	}
	if got.TranscodeWorkDir != "/srv/moss/transcode" {
		t.Errorf("work dir = %q, want the stored value", got.TranscodeWorkDir)
	}
	if got.HTTPAddr != cfg.HTTPAddr {
		t.Errorf("read-only setting changed: %q", got.HTTPAddr)
	}
}

func TestApplyStoredRejectsBadValue(t *testing.T) {
	if _, err := ApplyStored(Config{}, map[string]string{"MOSS_TRANSCODE_MAX_STREAMS": "-1"}); err == nil {
		t.Fatal("expected an error for a stored max streams of -1")
	}
}

func TestSettingsAdvanced(t *testing.T) {
	advanced := map[string]bool{}
	for _, k := range []string{
		"MOSS_HTTP_ADDR", "MOSS_DATA_DIR", "MOSS_WEB_DIR", "MOSS_DB_DRIVER", "MOSS_DB_DSN", "MOSS_LOG_LEVEL",
		"MOSS_SEGMENT_DURATION_MS", "MOSS_PLAYBACK_LINK_TTL", "MOSS_FFMPEG_PATH",
		"MOSS_TRANSCODE_CACHE_BYTES", "MOSS_TRANSCODE_MAX_CONCURRENT",
		"MOSS_HWACCEL_DEVICE", "MOSS_HWACCEL_DECODE", "MOSS_HWACCEL_MAX_SESSIONS", "MOSS_HWACCEL_PREFER",
		"MOSS_SESSION_TTL", "MOSS_SESSION_MAX_AGE", "MOSS_COOKIE_SECURE",
		"MOSS_SIGNING_KEY", "MOSS_SETUP_CODE",
		"MOSS_TASK_CPU_SLOTS", "MOSS_TASK_TMDB_SLOTS", "MOSS_TASK_AGE_AFTER", "MOSS_JOB_KEEP",
		"MOSS_JOB_MAX_AGE", "MOSS_JOB_LOG_MAX_AGE", "MOSS_TMDB_RATE", "MOSS_TMDB_BURST", "MOSS_TMDB_TASK_SHARE",
	} {
		advanced[k] = true
	}
	for _, s := range Settings() {
		if s.Advanced != advanced[s.Key] {
			t.Errorf("%s: Advanced = %v, want %v", s.Key, s.Advanced, advanced[s.Key])
		}
	}
}

func TestParseSettingJobRetentionAndTMDBLimits(t *testing.T) {
	tests := []struct {
		key     string
		raw     string
		want    SettingValue
		wantErr bool
	}{
		{key: "MOSS_JOB_KEEP", raw: "50", want: SettingValue{Integer: 50}},
		{key: "MOSS_JOB_KEEP", raw: "0", wantErr: true},
		{key: "MOSS_JOB_MAX_AGE", raw: "48h", want: SettingValue{String: "48h0m0s"}},
		{key: "MOSS_JOB_MAX_AGE", raw: "-1h", wantErr: true},
		{key: "MOSS_JOB_LOG_MAX_AGE", raw: "12h", want: SettingValue{String: "12h0m0s"}},
		{key: "MOSS_TMDB_RATE", raw: "20", want: SettingValue{Integer: 20}},
		{key: "MOSS_TMDB_RATE", raw: "0", wantErr: true},
		{key: "MOSS_TMDB_BURST", raw: "5", want: SettingValue{Integer: 5}},
		{key: "MOSS_TMDB_TASK_SHARE", raw: "100", want: SettingValue{Integer: 100}},
		{key: "MOSS_TMDB_TASK_SHARE", raw: "101", wantErr: true},
		{key: "MOSS_TMDB_TASK_SHARE", raw: "0", wantErr: true},
	}
	for _, tt := range tests {
		s, ok := LookupSetting(tt.key)
		if !ok {
			t.Fatalf("%s is not registered", tt.key)
		}
		got, err := s.Parse(tt.raw)
		if (err != nil) != tt.wantErr || (err == nil && got != tt.want) {
			t.Errorf("Parse(%s, %q) = %+v, %v; want %+v, error %v", tt.key, tt.raw, got, err, tt.want, tt.wantErr)
		}
	}
}

func TestApplyStoredJobRetentionAndTMDBLimits(t *testing.T) {
	got, err := ApplyStored(Config{}, map[string]string{
		"MOSS_JOB_KEEP": "10", "MOSS_JOB_MAX_AGE": "24h", "MOSS_JOB_LOG_MAX_AGE": "48h",
		"MOSS_TMDB_RATE": "20", "MOSS_TMDB_BURST": "30", "MOSS_TMDB_TASK_SHARE": "50",
	})
	if err != nil {
		t.Fatal(err)
	}
	keep, maxAge, logAge := got.JobRetention()
	if keep != 10 || maxAge != 24*time.Hour || logAge != 24*time.Hour {
		t.Errorf("retention = %d %v %v, want 10 24h 24h (the log age is capped by the job age)", keep, maxAge, logAge)
	}
	rate, burst, share := got.TMDBLimits()
	if rate != 20 || burst != 30 || share != 0.5 {
		t.Errorf("limits = %v %d %v, want 20 30 0.5", rate, burst, share)
	}
}

func TestZeroConfigUsesRetentionAndLimitDefaults(t *testing.T) {
	keep, maxAge, logAge := Config{}.JobRetention()
	if keep != DefaultJobKeep || maxAge != DefaultJobMaxAge || logAge != DefaultJobLogMaxAge {
		t.Errorf("retention = %d %v %v, want the defaults", keep, maxAge, logAge)
	}
	rate, burst, share := Config{}.TMDBLimits()
	if rate != DefaultTMDBRate || burst != DefaultTMDBBurst || share != 0.8 {
		t.Errorf("limits = %v %d %v, want the defaults", rate, burst, share)
	}
}

func TestHardwareDecodeAndPreferDefaultToARealChoice(t *testing.T) {
	for key, want := range map[string]string{"MOSS_HWACCEL_DECODE": "off", "MOSS_HWACCEL_PREFER": "efficiency"} {
		s, ok := LookupSetting(key)
		if !ok {
			t.Fatalf("%s: no such setting", key)
		}
		if s.Default != want || !slices.Contains(s.Options, want) || slices.Contains(s.Options, "") {
			t.Errorf("%s: default %q, options %v", key, s.Default, s.Options)
		}
		// A value stored when the blank choice still existed keeps loading, as the default.
		if v, err := s.Parse(""); err != nil || v.String != want {
			t.Errorf("%s: Parse(\"\") = %v, %v; want %q", key, v, err, want)
		}
	}
}
