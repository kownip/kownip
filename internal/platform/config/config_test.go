package config

import (
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/secrets"
)

var allEnv = []string{
	"MOSS_HTTP_ADDR",
	"MOSS_DATA_DIR",
	"MOSS_WEB_DIR",
	"MOSS_DB_DRIVER",
	"MOSS_DB_DSN",
	"MOSS_LOG_LEVEL",
	"MOSS_PLAYBACK_LINK_TTL",
	"MOSS_SESSION_IDLE",
	"MOSS_SESSION_DROP",
	"MOSS_SESSION_TTL",
	"MOSS_SESSION_MAX_AGE",
	"MOSS_COOKIE_SECURE",
	"MOSS_SEGMENT_DURATION_MS",
	"MOSS_FFMPEG_PATH",
	"MOSS_TRANSCODE_WORK_DIR",
	"MOSS_TRANSCODE_CACHE_BYTES",
	"MOSS_TRANSCODE_MAX_CONCURRENT",
	"MOSS_TRANSCODE_MAX_STREAMS",
	"MOSS_TASK_WORKERS",
	"MOSS_TASK_DISK_SLOTS",
	"MOSS_TASK_CPU_SLOTS",
	"MOSS_TASK_TMDB_SLOTS",
	"MOSS_TASK_AGE_AFTER",
	"MOSS_JOB_KEEP",
	"MOSS_JOB_MAX_AGE",
	"MOSS_JOB_LOG_MAX_AGE",
	"MOSS_TMDB_RATE",
	"MOSS_TMDB_BURST",
	"MOSS_TMDB_TASK_SHARE",
	"MOSS_SUBTITLE_DEFAULT_LANGUAGE",
	"MOSS_SUBTITLE_DEFAULT_MODE",
	"MOSS_AUDIO_DEFAULT_LANGUAGE",
	"MOSS_AUDIO_USE_DEFAULT_TRACK",
	"MOSS_RESUME_MIN_PERCENT",
	"MOSS_RESUME_MAX_PERCENT",
	"MOSS_SERVER_NAME",
	"MOSS_LIBRARY_SCAN_INTERVAL",
	"MOSS_METADATA_LANGUAGE",
	"MOSS_METADATA_COUNTRY",
	"MOSS_SIGNING_KEY",
	"MOSS_SIGNING_KEY_FILE",
	"MOSS_TMDB_API_KEY",
	"MOSS_TMDB_API_KEY_FILE",
}

func setEnv(t *testing.T, env map[string]string) {
	t.Helper()
	t.Setenv("HOME", t.TempDir())
	for _, key := range allEnv {
		t.Setenv(key, "")
	}
	for key, value := range env {
		t.Setenv(key, value)
	}
}

func TestLoad(t *testing.T) {
	tests := []struct {
		name    string
		env     map[string]string
		want    Config
		wantErr string
	}{
		{
			name: "defaults",
			env:  map[string]string{"MOSS_SIGNING_KEY": "secret"},
			want: Config{
				HTTPAddr:   "127.0.0.1:8080",
				DataDir:    "data",
				DBDriver:   "sqlite",
				DBDSN:      filepath.Join("data", "moss.db"),
				LogLevel:   "info",
				SigningKey: secrets.New("secret"),

				PlaybackLinkTTL:   DefaultPlaybackLinkTTL,
				SessionIdle:       DefaultSessionIdle,
				SessionDrop:       DefaultSessionDrop,
				AuthSessionTTL:    DefaultAuthSessionTTL,
				AuthSessionMaxAge: DefaultAuthSessionMaxAge,
				TranscodeWorkDir:  filepath.Join("data", "transcode"),
				HWAccelDecode:     "off", HWAccelPrefer: "efficiency",
				SearchOnlinePerMinute: 10, SearchAliasLanguages: "en", SearchAliasCountries: "US", TitleMetadataMaxAge: DefaultTitleMetadataMaxAge, TaskAgeAfter: DefaultTaskAgeAfter,
				SubtitleDefaultLanguage: "none", SubtitleDefaultMode: "off", AudioDefaultLanguage: "none", AudioUseDefaultTrack: true, ResumeMaxPercent: 90,
				ServerName: "", LibraryScanInterval: "manual", MetadataLanguage: "en-US", MetadataCountry: "US",
			},
		},
		{
			name: "all values set",
			env: map[string]string{
				"MOSS_HTTP_ADDR":                "127.0.0.1:9090",
				"MOSS_DATA_DIR":                 "/var/lib/moss",
				"MOSS_DB_DRIVER":                "postgres",
				"MOSS_DB_DSN":                   "postgres://moss@localhost/moss",
				"MOSS_LOG_LEVEL":                "DEBUG",
				"MOSS_SEGMENT_DURATION_MS":      "6000",
				"MOSS_PLAYBACK_LINK_TTL":        "90m",
				"MOSS_SESSION_IDLE":             "45s",
				"MOSS_SESSION_DROP":             "10m",
				"MOSS_FFMPEG_PATH":              "/usr/bin/ffmpeg",
				"MOSS_TRANSCODE_WORK_DIR":       "/var/cache/moss/transcode",
				"MOSS_TRANSCODE_CACHE_BYTES":    "4294967296",
				"MOSS_TRANSCODE_MAX_CONCURRENT": "2",
				"MOSS_TRANSCODE_MAX_STREAMS":    "3",
				"MOSS_SIGNING_KEY":              "secret",
			},
			want: Config{
				HTTPAddr:          "127.0.0.1:9090",
				DataDir:           "/var/lib/moss",
				DBDriver:          "postgres",
				DBDSN:             "postgres://moss@localhost/moss",
				LogLevel:          "debug",
				SegmentDurationMS: 6000,
				PlaybackLinkTTL:   90 * time.Minute,
				SessionIdle:       45 * time.Second,
				SessionDrop:       10 * time.Minute,
				AuthSessionTTL:    DefaultAuthSessionTTL,
				AuthSessionMaxAge: DefaultAuthSessionMaxAge,
				FFmpegPath:        "/usr/bin/ffmpeg",
				TranscodeWorkDir:  "/var/cache/moss/transcode",
				HWAccelDecode:     "off", HWAccelPrefer: "efficiency",
				TranscodeCacheBytes:    4294967296,
				TranscodeMaxConcurrent: 2,
				TranscodeMaxStreams:    3,
				SearchOnlinePerMinute:  10, SearchAliasLanguages: "en", SearchAliasCountries: "US", TitleMetadataMaxAge: DefaultTitleMetadataMaxAge, TaskAgeAfter: DefaultTaskAgeAfter,
				SubtitleDefaultLanguage: "none", SubtitleDefaultMode: "off", AudioDefaultLanguage: "none", AudioUseDefaultTrack: true, ResumeMaxPercent: 90,
				ServerName: "", LibraryScanInterval: "manual", MetadataLanguage: "en-US", MetadataCountry: "US",
				SigningKey: secrets.New("secret"),
			},
		},
		{
			name: "auth settings",
			env: map[string]string{
				"MOSS_SIGNING_KEY":     "secret",
				"MOSS_SESSION_TTL":     "1h",
				"MOSS_SESSION_MAX_AGE": "2h",
				"MOSS_COOKIE_SECURE":   "true",
			},
			want: Config{
				HTTPAddr:          "127.0.0.1:8080",
				DataDir:           "data",
				DBDriver:          "sqlite",
				DBDSN:             filepath.Join("data", "moss.db"),
				LogLevel:          "info",
				SigningKey:        secrets.New("secret"),
				PlaybackLinkTTL:   DefaultPlaybackLinkTTL,
				SessionIdle:       DefaultSessionIdle,
				SessionDrop:       DefaultSessionDrop,
				AuthSessionTTL:    time.Hour,
				AuthSessionMaxAge: 2 * time.Hour,
				CookieSecure:      true,
				TranscodeWorkDir:  filepath.Join("data", "transcode"),
				HWAccelDecode:     "off", HWAccelPrefer: "efficiency",
				SearchOnlinePerMinute: 10, SearchAliasLanguages: "en", SearchAliasCountries: "US", TitleMetadataMaxAge: DefaultTitleMetadataMaxAge, TaskAgeAfter: DefaultTaskAgeAfter,
				SubtitleDefaultLanguage: "none", SubtitleDefaultMode: "off", AudioDefaultLanguage: "none", AudioUseDefaultTrack: true, ResumeMaxPercent: 90,
				ServerName: "", LibraryScanInterval: "manual", MetadataLanguage: "en-US", MetadataCountry: "US",
			},
		},
		{
			name:    "postgres requires a DSN",
			env:     map[string]string{"MOSS_DB_DRIVER": "postgres", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_DB_DSN",
		},
		{
			name:    "invalid driver",
			env:     map[string]string{"MOSS_DB_DRIVER": "mysql", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_DB_DRIVER",
		},
		{
			name:    "invalid log level",
			env:     map[string]string{"MOSS_LOG_LEVEL": "verbose", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_LOG_LEVEL",
		},
		{
			name:    "invalid listen address",
			env:     map[string]string{"MOSS_HTTP_ADDR": "8080", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "host:port",
		},
		{
			name:    "missing signing key",
			env:     map[string]string{},
			wantErr: "MOSS_SIGNING_KEY",
		},
		{
			name:    "unparsable playback link ttl",
			env:     map[string]string{"MOSS_PLAYBACK_LINK_TTL": "long", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_PLAYBACK_LINK_TTL",
		},
		{
			name:    "negative playback link ttl",
			env:     map[string]string{"MOSS_PLAYBACK_LINK_TTL": "-1h", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_PLAYBACK_LINK_TTL",
		},
		{
			name:    "unparsable session idle",
			env:     map[string]string{"MOSS_SESSION_IDLE": "soon", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_SESSION_IDLE",
		},
		{
			name:    "unparsable session drop",
			env:     map[string]string{"MOSS_SESSION_DROP": "later", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_SESSION_DROP",
		},
		{
			name:    "unparsable auth session ttl",
			env:     map[string]string{"MOSS_SESSION_TTL": "long", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_SESSION_TTL",
		},
		{
			name:    "negative auth session ttl",
			env:     map[string]string{"MOSS_SESSION_TTL": "-1h", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_SESSION_TTL",
		},
		{
			name:    "unparsable auth session max age",
			env:     map[string]string{"MOSS_SESSION_MAX_AGE": "long", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_SESSION_MAX_AGE",
		},
		{
			name:    "negative auth session max age",
			env:     map[string]string{"MOSS_SESSION_MAX_AGE": "-1h", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_SESSION_MAX_AGE",
		},
		{
			name: "max age shorter than ttl",
			env: map[string]string{
				"MOSS_SESSION_TTL": "2h", "MOSS_SESSION_MAX_AGE": "1h", "MOSS_SIGNING_KEY": "secret",
			},
			wantErr: "MOSS_SESSION_MAX_AGE must not be shorter",
		},
		{
			name:    "unparsable cookie secure",
			env:     map[string]string{"MOSS_COOKIE_SECURE": "maybe", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_COOKIE_SECURE",
		},
		{
			name:    "unparsable segment duration",
			env:     map[string]string{"MOSS_SEGMENT_DURATION_MS": "soon", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_SEGMENT_DURATION_MS",
		},
		{
			name:    "unparsable transcode cache size",
			env:     map[string]string{"MOSS_TRANSCODE_CACHE_BYTES": "lots", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_TRANSCODE_CACHE_BYTES",
		},
		{
			name:    "negative transcode cache size",
			env:     map[string]string{"MOSS_TRANSCODE_CACHE_BYTES": "-1", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_TRANSCODE_CACHE_BYTES",
		},
		{
			name:    "unparsable transcode max concurrent",
			env:     map[string]string{"MOSS_TRANSCODE_MAX_CONCURRENT": "two", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_TRANSCODE_MAX_CONCURRENT",
		},
		{
			name:    "negative transcode max concurrent",
			env:     map[string]string{"MOSS_TRANSCODE_MAX_CONCURRENT": "-1", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_TRANSCODE_MAX_CONCURRENT",
		},
		{
			name:    "unparsable task workers",
			env:     map[string]string{"MOSS_TASK_WORKERS": "many", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_TASK_WORKERS",
		},
		{
			name:    "bad task aging threshold",
			env:     map[string]string{"MOSS_TASK_AGE_AFTER": "0s", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_TASK_AGE_AFTER",
		},
		{
			name:    "zero job history age",
			env:     map[string]string{"MOSS_JOB_MAX_AGE": "0s", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_JOB_MAX_AGE",
		},
		{
			name:    "unparsable job log age",
			env:     map[string]string{"MOSS_JOB_LOG_MAX_AGE": "week", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_JOB_LOG_MAX_AGE",
		},
		{
			name:    "negative finished jobs kept",
			env:     map[string]string{"MOSS_JOB_KEEP": "-1", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_JOB_KEEP",
		},
		{
			name:    "tmdb task share over 100 percent",
			env:     map[string]string{"MOSS_TMDB_TASK_SHARE": "150", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_TMDB_TASK_SHARE",
		},
		{
			name:    "negative task tmdb slots",
			env:     map[string]string{"MOSS_TASK_TMDB_SLOTS": "-1", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_TASK_TMDB_SLOTS",
		},
		{
			name:    "unparsable transcode max streams",
			env:     map[string]string{"MOSS_TRANSCODE_MAX_STREAMS": "many", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_TRANSCODE_MAX_STREAMS",
		},
		{
			name:    "negative transcode max streams",
			env:     map[string]string{"MOSS_TRANSCODE_MAX_STREAMS": "-1", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_TRANSCODE_MAX_STREAMS",
		},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			setEnv(t, tc.env)
			cfg, err := Load()
			if err == nil {
				err = cfg.Validate()
			}
			if tc.wantErr != "" {
				if err == nil {
					t.Fatalf("got nil error, want one containing %q", tc.wantErr)
				}
				if !strings.Contains(err.Error(), tc.wantErr) {
					t.Fatalf("error %q does not contain %q", err, tc.wantErr)
				}
				return
			}
			if err != nil {
				t.Fatalf("unexpected error: %v", err)
			}
			if !reflect.DeepEqual(cfg, tc.want) {
				t.Errorf("Config = %+v, want %+v", cfg, tc.want)
			}
		})
	}
}

func TestValidate(t *testing.T) {
	valid := Config{
		HTTPAddr:   ":8080",
		DataDir:    "data",
		DBDriver:   "sqlite",
		DBDSN:      filepath.Join("data", "moss.db"),
		LogLevel:   "info",
		SigningKey: secrets.New("secret"),
	}
	if err := valid.Validate(); err != nil {
		t.Fatalf("valid Config: %v", err)
	}

	tests := []struct {
		name    string
		mutate  func(*Config)
		wantErr string
	}{
		{name: "empty listen address", mutate: func(c *Config) { c.HTTPAddr = "" }, wantErr: "MOSS_HTTP_ADDR"},
		{name: "negative session idle", mutate: func(c *Config) { c.SessionIdle = -time.Second }, wantErr: "MOSS_SESSION_IDLE"},
		{name: "negative session drop", mutate: func(c *Config) { c.SessionDrop = -time.Second }, wantErr: "MOSS_SESSION_DROP"},
		{name: "negative auth session ttl", mutate: func(c *Config) { c.AuthSessionTTL = -time.Second }, wantErr: "MOSS_SESSION_TTL"},
		{name: "negative auth session max age", mutate: func(c *Config) { c.AuthSessionMaxAge = -time.Second }, wantErr: "MOSS_SESSION_MAX_AGE"},
		{name: "auth max age shorter than ttl", mutate: func(c *Config) {
			c.AuthSessionTTL, c.AuthSessionMaxAge = 2*time.Hour, time.Hour
		}, wantErr: "MOSS_SESSION_MAX_AGE must not be shorter"},
		{name: "session drop shorter than idle", mutate: func(c *Config) {
			c.SessionIdle, c.SessionDrop = time.Minute, 30*time.Second
		}, wantErr: "MOSS_SESSION_DROP must not be shorter"},
		{name: "listen address without port", mutate: func(c *Config) { c.HTTPAddr = "localhost" }, wantErr: "host:port"},
		{name: "empty data dir", mutate: func(c *Config) { c.DataDir = "" }, wantErr: "MOSS_DATA_DIR"},
		{name: "web dir missing", mutate: func(c *Config) { c.WebDir = filepath.Join(t.TempDir(), "missing") }, wantErr: "MOSS_WEB_DIR"},
		{name: "web dir without index.html", mutate: func(c *Config) { c.WebDir = t.TempDir() }, wantErr: "index.html"},
		{name: "empty driver", mutate: func(c *Config) { c.DBDriver = "" }, wantErr: "MOSS_DB_DRIVER"},
		{name: "empty DSN", mutate: func(c *Config) { c.DBDSN = "" }, wantErr: "MOSS_DB_DSN"},
		{name: "empty log level", mutate: func(c *Config) { c.LogLevel = "" }, wantErr: "MOSS_LOG_LEVEL"},
		{name: "empty signing key", mutate: func(c *Config) { c.SigningKey = secrets.Secret{} }, wantErr: "MOSS_SIGNING_KEY"},
		{name: "negative transcode cache", mutate: func(c *Config) { c.TranscodeCacheBytes = -1 }, wantErr: "MOSS_TRANSCODE_CACHE_BYTES"},
		{name: "negative max concurrent", mutate: func(c *Config) { c.TranscodeMaxConcurrent = -1 }, wantErr: "MOSS_TRANSCODE_MAX_CONCURRENT"},
		{name: "negative task workers", mutate: func(c *Config) { c.TaskWorkers = -1 }, wantErr: "MOSS_TASK_WORKERS"},
		{name: "negative max streams", mutate: func(c *Config) { c.TranscodeMaxStreams = -1 }, wantErr: "MOSS_TRANSCODE_MAX_STREAMS"},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			cfg := valid
			tc.mutate(&cfg)
			err := cfg.Validate()
			if err == nil {
				t.Fatal("Validate returned nil")
			}
			if !strings.Contains(err.Error(), tc.wantErr) {
				t.Errorf("error %q does not contain %q", err, tc.wantErr)
			}
		})
	}
}

func TestTMDBAPIKey(t *testing.T) {
	t.Setenv("HOME", t.TempDir())
	dir := t.TempDir()
	write := func(name, content string) string {
		t.Helper()
		path := filepath.Join(dir, name)
		if err := os.WriteFile(path, []byte(content), 0o600); err != nil {
			t.Fatal(err)
		}
		return path
	}

	tests := []struct {
		name    string
		env     func() map[string]string
		wantKey string
		wantErr string
	}{
		{name: "unset is allowed", env: func() map[string]string { return nil }},
		{
			name:    "from the environment",
			env:     func() map[string]string { return map[string]string{"MOSS_TMDB_API_KEY": "abc123"} },
			wantKey: "abc123",
		},
		{
			name: "from a file, trailing newline trimmed",
			env: func() map[string]string {
				return map[string]string{"MOSS_TMDB_API_KEY_FILE": write("tmdb", "abc123\n")}
			},
			wantKey: "abc123",
		},
		{
			name: "both set",
			env: func() map[string]string {
				return map[string]string{"MOSS_TMDB_API_KEY": "abc123", "MOSS_TMDB_API_KEY_FILE": write("both", "x")}
			},
			wantErr: "not both",
		},
		{
			name: "empty file",
			env: func() map[string]string {
				return map[string]string{"MOSS_TMDB_API_KEY_FILE": write("empty", " \n")}
			},
			wantErr: "MOSS_TMDB_API_KEY_FILE",
		},
		{
			name: "missing file",
			env: func() map[string]string {
				return map[string]string{"MOSS_TMDB_API_KEY_FILE": filepath.Join(dir, "nope")}
			},
			wantErr: "MOSS_TMDB_API_KEY_FILE",
		},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			env := tc.env()
			if env == nil {
				env = map[string]string{}
			}
			env["MOSS_SIGNING_KEY"] = "secret"
			setEnv(t, env)
			cfg, err := Load()
			if tc.wantErr != "" {
				if err == nil || !strings.Contains(err.Error(), tc.wantErr) {
					t.Fatalf("err = %v, want one containing %q", err, tc.wantErr)
				}
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			if got := cfg.TMDBAPIKey.Reveal(); got != tc.wantKey {
				t.Errorf("TMDBAPIKey = %q, want %q", got, tc.wantKey)
			}
			if cfg.TMDBAPIKey.IsSet() != (tc.wantKey != "") {
				t.Errorf("IsSet = %v for key %q", cfg.TMDBAPIKey.IsSet(), tc.wantKey)
			}
			if err := cfg.Validate(); err != nil {
				t.Errorf("an optional TMDB key broke Validate: %v", err)
			}
		})
	}
}

func TestTMDBLocalKey(t *testing.T) {
	home := t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("MOSS_TMDB_API_KEY", "")
	t.Setenv("MOSS_TMDB_API_KEY_FILE", "")
	dir := filepath.Join(home, ".config")
	if err := os.MkdirAll(dir, 0o700); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(dir, "moss-tmdb-key")
	if err := os.WriteFile(path, []byte("local-key\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	key, err := tmdbSecret()
	if err != nil || key.Reveal() != "local-key" {
		t.Fatalf("local key not loaded: %v", err)
	}
	t.Setenv("MOSS_TMDB_API_KEY", "override")
	key, err = tmdbSecret()
	if err != nil || key.Reveal() != "override" {
		t.Fatalf("environment key not used: %v", err)
	}
	t.Setenv("MOSS_TMDB_API_KEY", "")
	if err := os.WriteFile(path, []byte(" \n"), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := tmdbSecret(); err == nil {
		t.Fatal("empty local key accepted")
	}
}

func TestSigningKeyFromFile(t *testing.T) {
	path := filepath.Join(t.TempDir(), "signing")
	if err := os.WriteFile(path, []byte("from-file\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	setEnv(t, map[string]string{"MOSS_SIGNING_KEY_FILE": path})
	cfg, err := Load()
	if err != nil {
		t.Fatal(err)
	}
	if err := cfg.Validate(); err != nil {
		t.Fatal(err)
	}
	if cfg.SigningKey.Reveal() != "from-file" {
		t.Errorf("SigningKey = %q", cfg.SigningKey.Reveal())
	}
}

func TestConfigDoesNotLeakSecrets(t *testing.T) {
	setEnv(t, map[string]string{
		"MOSS_SIGNING_KEY":  "signing-key-value",
		"MOSS_TMDB_API_KEY": "tmdb-key-value",
	})
	cfg, err := Load()
	if err != nil {
		t.Fatal(err)
	}
	for _, out := range []string{
		fmt.Sprintf("%v", cfg), fmt.Sprintf("%+v", cfg), fmt.Sprintf("%#v", cfg),
	} {
		if strings.Contains(out, "signing-key-value") || strings.Contains(out, "tmdb-key-value") {
			t.Errorf("printing the config leaked a secret: %s", out)
		}
	}
}

func TestSecretFileErrorsDoNotRevealContents(t *testing.T) {
	path := filepath.Join(t.TempDir(), "both")
	if err := os.WriteFile(path, []byte("file-secret-value"), 0o600); err != nil {
		t.Fatal(err)
	}
	setEnv(t, map[string]string{"MOSS_TMDB_API_KEY": "env-secret-value", "MOSS_TMDB_API_KEY_FILE": path})
	_, err := Load()
	if err == nil {
		t.Fatal("expected an error")
	}
	if strings.Contains(err.Error(), "env-secret-value") || strings.Contains(err.Error(), "file-secret-value") {
		t.Errorf("error leaked a secret: %v", err)
	}
}

func TestLoadPlaybackDefaults(t *testing.T) {
	base := map[string]string{"MOSS_SIGNING_KEY": "k"}
	load := func(t *testing.T, env map[string]string) (Config, error) {
		t.Helper()
		for k, v := range base {
			t.Setenv(k, v)
		}
		for k, v := range env {
			t.Setenv(k, v)
		}
		return Load()
	}

	cfg, err := load(t, map[string]string{
		"MOSS_SUBTITLE_DEFAULT_MODE": "always", "MOSS_SUBTITLE_DEFAULT_LANGUAGE": "fr",
		"MOSS_AUDIO_USE_DEFAULT_TRACK": "false", "MOSS_RESUME_MIN_PERCENT": "5", "MOSS_RESUME_MAX_PERCENT": "95",
	})
	if err != nil {
		t.Fatalf("Load: %v", err)
	}
	if cfg.SubtitleDefaultMode != "always" || cfg.SubtitleDefaultLanguage != "fr" || cfg.AudioUseDefaultTrack ||
		cfg.ResumeMinPercent != 5 || cfg.ResumeMaxPercent != 95 {
		t.Fatalf("playback defaults = %+v", cfg)
	}

	for _, env := range []map[string]string{
		{"MOSS_SUBTITLE_DEFAULT_MODE": "sometimes"},
		{"MOSS_AUDIO_USE_DEFAULT_TRACK": "maybe"},
		{"MOSS_RESUME_MAX_PERCENT": "0"},
		{"MOSS_RESUME_MAX_PERCENT": "101"},
		{"MOSS_RESUME_MIN_PERCENT": "-1"},
	} {
		if _, err := load(t, env); err == nil {
			t.Errorf("Load(%v) accepted an invalid value", env)
		}
	}
}

func TestScanIntervalSeconds(t *testing.T) {
	for option, want := range map[string]int{"manual": 0, "15m": 900, "1h": 3600, "6h": 21600, "24h": 86400, "": 0} {
		if got := ScanIntervalSeconds(option); got != want {
			t.Errorf("ScanIntervalSeconds(%q) = %d, want %d", option, got, want)
		}
	}
}

func TestDefaultFFmpeg(t *testing.T) {
	dir := t.TempDir()
	bin := filepath.Join(dir, "ffmpeg")
	if err := os.WriteFile(bin, []byte("#!/bin/sh\n"), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", dir)

	t.Run("unset takes the one on PATH", func(t *testing.T) {
		os.Unsetenv("MOSS_FFMPEG_PATH")
		if got := defaultFFmpeg(); got != bin {
			t.Errorf("got %q, want %q", got, bin)
		}
	})
	t.Run("set wins", func(t *testing.T) {
		t.Setenv("MOSS_FFMPEG_PATH", "/opt/ffmpeg")
		if got := defaultFFmpeg(); got != "/opt/ffmpeg" {
			t.Errorf("got %q", got)
		}
	})
	t.Run("empty turns transcoding off", func(t *testing.T) {
		t.Setenv("MOSS_FFMPEG_PATH", "")
		if got := defaultFFmpeg(); got != "" {
			t.Errorf("got %q, want empty", got)
		}
	})
	t.Run("nothing on PATH is empty", func(t *testing.T) {
		os.Unsetenv("MOSS_FFMPEG_PATH")
		t.Setenv("PATH", t.TempDir())
		if got := defaultFFmpeg(); got != "" {
			t.Errorf("got %q, want empty", got)
		}
	})
}
