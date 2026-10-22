package config

import (
	"path/filepath"
	"reflect"
	"strings"
	"testing"
)

var allEnv = []string{
	"MOSS_HTTP_ADDR",
	"MOSS_DATA_DIR",
	"MOSS_DB_DRIVER",
	"MOSS_DB_DSN",
	"MOSS_LOG_LEVEL",
	"MOSS_SEGMENT_DURATION_MS",
	"MOSS_SIGNING_KEY",
}

func setEnv(t *testing.T, env map[string]string) {
	t.Helper()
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
				HTTPAddr:   ":8080",
				DataDir:    "data",
				DBDriver:   "sqlite",
				DBDSN:      filepath.Join("data", "moss.db"),
				LogLevel:   "info",
				SigningKey: "secret",
			},
		},
		{
			name: "all values set",
			env: map[string]string{
				"MOSS_HTTP_ADDR":           "127.0.0.1:9090",
				"MOSS_DATA_DIR":            "/var/lib/moss",
				"MOSS_DB_DRIVER":           "postgres",
				"MOSS_DB_DSN":              "postgres://moss@localhost/moss",
				"MOSS_LOG_LEVEL":           "DEBUG",
				"MOSS_SEGMENT_DURATION_MS": "6000",
				"MOSS_SIGNING_KEY":         "secret",
			},
			want: Config{
				HTTPAddr:          "127.0.0.1:9090",
				DataDir:           "/var/lib/moss",
				DBDriver:          "postgres",
				DBDSN:             "postgres://moss@localhost/moss",
				LogLevel:          "debug",
				SegmentDurationMS: 6000,
				SigningKey:        "secret",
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
			name:    "unparsable segment duration",
			env:     map[string]string{"MOSS_SEGMENT_DURATION_MS": "soon", "MOSS_SIGNING_KEY": "secret"},
			wantErr: "MOSS_SEGMENT_DURATION_MS",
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
		SigningKey: "secret",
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
		{name: "listen address without port", mutate: func(c *Config) { c.HTTPAddr = "localhost" }, wantErr: "host:port"},
		{name: "empty data dir", mutate: func(c *Config) { c.DataDir = "" }, wantErr: "MOSS_DATA_DIR"},
		{name: "empty driver", mutate: func(c *Config) { c.DBDriver = "" }, wantErr: "MOSS_DB_DRIVER"},
		{name: "empty DSN", mutate: func(c *Config) { c.DBDSN = "" }, wantErr: "MOSS_DB_DSN"},
		{name: "empty log level", mutate: func(c *Config) { c.LogLevel = "" }, wantErr: "MOSS_LOG_LEVEL"},
		{name: "empty signing key", mutate: func(c *Config) { c.SigningKey = "" }, wantErr: "MOSS_SIGNING_KEY"},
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
