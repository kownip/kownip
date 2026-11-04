package config

import (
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
		"MOSS_TRANSCODE_MAX_CONCURRENT", "MOSS_TRANSCODE_MAX_STREAMS",
		"MOSS_JOB_CONCURRENCY", "MOSS_JOB_LOG_ENTRIES",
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
		"MOSS_JOB_CONCURRENCY", "MOSS_JOB_LOG_ENTRIES", "MOSS_LOG_LEVEL",
		"MOSS_TRANSCODE_MAX_STREAMS", "MOSS_TRANSCODE_MAX_CONCURRENT",
		"MOSS_PLAYBACK_LINK_TTL",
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
		{key: "MOSS_JOB_CONCURRENCY", raw: "3", want: SettingValue{Integer: 3}},
		{key: "MOSS_JOB_CONCURRENCY", raw: "0", wantErr: true},
		{key: "MOSS_JOB_CONCURRENCY", raw: "two", wantErr: true},
		{key: "MOSS_JOB_LOG_ENTRIES", raw: "1", want: SettingValue{Integer: 1}},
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
		HTTPAddr:       "127.0.0.1:8080",
		DataDir:        "data",
		DBDriver:       "sqlite",
		DBDSN:          "data/moss.db",
		LogLevel:       "info",
		JobConcurrency: 2,
		JobLogEntries:  500,
	}
	env := map[string]string{
		"MOSS_JOB_CONCURRENCY": "4",
	}
	stored := map[string]string{
		"MOSS_JOB_CONCURRENCY": "3",
		"MOSS_LOG_LEVEL":       "debug",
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

	if got := byKey["MOSS_JOB_CONCURRENCY"]; got.Source != SourceStored || got.Value.Integer != 3 {
		t.Errorf("stored concurrency = %+v, want stored 3", got)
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
		DataDir:        "data",
		DBDriver:       "sqlite",
		DBDSN:          "data/moss.db",
		LogLevel:       "warn",
		JobConcurrency: 4,
		JobLogEntries:  500,
	}
	resolved, err := Resolve(cfg, nil, func(key string) (string, bool) {
		switch key {
		case "MOSS_JOB_CONCURRENCY":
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
		if r.Key == "MOSS_JOB_CONCURRENCY" {
			if r.Source != SourceEnv || r.Value.Integer != 4 {
				t.Errorf("concurrency = %+v, want env 4", r)
			}
		}
	}
}

func TestApplyStored(t *testing.T) {
	cfg := Config{
		LogLevel:               "info",
		JobConcurrency:         2,
		JobLogEntries:          500,
		TranscodeMaxStreams:    0,
		TranscodeMaxConcurrent: 0,
		PlaybackLinkTTL:        6 * time.Hour,
	}
	got, err := ApplyStored(cfg, map[string]string{
		"MOSS_JOB_CONCURRENCY":          "5",
		"MOSS_JOB_LOG_ENTRIES":          "100",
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
	if got.JobConcurrency != 5 || got.JobLogEntries != 100 || got.LogLevel != "error" {
		t.Errorf("job/log settings = %+v", got)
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
	if _, err := ApplyStored(Config{}, map[string]string{"MOSS_JOB_CONCURRENCY": "0"}); err == nil {
		t.Fatal("expected an error for a stored concurrency of 0")
	}
}

func TestSettingsAdvanced(t *testing.T) {
	advanced := map[string]bool{}
	for _, k := range []string{
		"MOSS_HTTP_ADDR", "MOSS_DATA_DIR", "MOSS_WEB_DIR", "MOSS_DB_DRIVER", "MOSS_DB_DSN", "MOSS_LOG_LEVEL",
		"MOSS_SEGMENT_DURATION_MS", "MOSS_PLAYBACK_LINK_TTL", "MOSS_FFMPEG_PATH",
		"MOSS_TRANSCODE_CACHE_BYTES", "MOSS_TRANSCODE_MAX_CONCURRENT", "MOSS_JOB_CONCURRENCY",
		"MOSS_JOB_LOG_ENTRIES", "MOSS_SESSION_TTL", "MOSS_SESSION_MAX_AGE", "MOSS_COOKIE_SECURE",
		"MOSS_SIGNING_KEY", "MOSS_SETUP_CODE",
	} {
		advanced[k] = true
	}
	for _, s := range Settings() {
		if s.Advanced != advanced[s.Key] {
			t.Errorf("%s: Advanced = %v, want %v", s.Key, s.Advanced, advanced[s.Key])
		}
	}
}
