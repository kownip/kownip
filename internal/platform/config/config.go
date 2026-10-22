// Package config loads moss settings from MOSS_* environment variables.
package config

import (
	"errors"
	"fmt"
	"net"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"time"

	"github.com/kownip/moss/internal/platform/secrets"
)

// Config is the process configuration.
type Config struct {
	HTTPAddr          string         // MOSS_HTTP_ADDR, "127.0.0.1:8080": loopback only until accounts exist
	DataDir           string         // MOSS_DATA_DIR, "data"
	DBDriver          string         // MOSS_DB_DRIVER, "sqlite" | "postgres"
	DBDSN             string         // MOSS_DB_DSN; defaults to <DataDir>/moss.db for sqlite
	LogLevel          string         // MOSS_LOG_LEVEL, "debug" | "info" | "warn" | "error"
	SegmentDurationMS uint64         // MOSS_SEGMENT_DURATION_MS, 0 means vod's default (4000)
	SigningKey        secrets.Secret // MOSS_SIGNING_KEY or MOSS_SIGNING_KEY_FILE, HMAC key for signed playback links
	TMDBAPIKey        secrets.Secret // MOSS_TMDB_API_KEY or MOSS_TMDB_API_KEY_FILE; optional, metadata lookups are skipped without it
	// PlaybackLinkTTL is how long a signed /video link stays valid, MOSS_PLAYBACK_LINK_TTL
	// ("6h"). It must outlast a viewing session: segments reuse the same link. Zero means
	// DefaultPlaybackLinkTTL.
	PlaybackLinkTTL time.Duration
}

// DefaultPlaybackLinkTTL covers a long film plus pauses.
const DefaultPlaybackLinkTTL = 6 * time.Hour

// Load reads the environment and applies defaults. Call Validate on the result.
func Load() (Config, error) {
	cfg := Config{
		HTTPAddr: env("MOSS_HTTP_ADDR", "127.0.0.1:8080"),
		DataDir:  env("MOSS_DATA_DIR", "data"),
		DBDriver: env("MOSS_DB_DRIVER", "sqlite"),
		DBDSN:    env("MOSS_DB_DSN", ""),
		LogLevel: strings.ToLower(env("MOSS_LOG_LEVEL", "info")),
	}
	var err error
	if cfg.SigningKey, err = secretEnv("MOSS_SIGNING_KEY"); err != nil {
		return Config{}, err
	}
	if cfg.TMDBAPIKey, err = secretEnv("MOSS_TMDB_API_KEY"); err != nil {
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
	if raw := env("MOSS_SEGMENT_DURATION_MS", ""); raw != "" {
		ms, err := strconv.ParseUint(raw, 10, 64)
		if err != nil {
			return Config{}, fmt.Errorf("config: MOSS_SEGMENT_DURATION_MS %q: %w", raw, err)
		}
		cfg.SegmentDurationMS = ms
	}
	return cfg, nil
}

// Validate reports every invalid setting in one error.
func (c Config) Validate() error {
	var errs []error
	if c.PlaybackLinkTTL < 0 {
		errs = append(errs, errors.New("config: MOSS_PLAYBACK_LINK_TTL must not be negative"))
	}

	if c.HTTPAddr == "" {
		errs = append(errs, errors.New("config: MOSS_HTTP_ADDR is required"))
	} else if _, _, err := net.SplitHostPort(c.HTTPAddr); err != nil {
		errs = append(errs, fmt.Errorf("config: MOSS_HTTP_ADDR %q must be host:port: %w", c.HTTPAddr, err))
	}

	if c.DataDir == "" {
		errs = append(errs, errors.New("config: MOSS_DATA_DIR is required"))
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
