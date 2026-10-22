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

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/metadata"
	"github.com/kownip/moss/internal/catalog/metadata/tmdb"
	"github.com/kownip/moss/internal/catalog/scan"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/db"
	"github.com/kownip/moss/internal/platform/jobs"
	"github.com/kownip/moss/internal/vodengine"
)

// Deps are the things New cannot build from configuration alone.
type Deps struct {
	// Engine probes and packages media (vod, or its stub). Required.
	Engine vodengine.Engine
	// Logger receives logs from every service; nil means slog.Default().
	Logger *slog.Logger
	// TMDBBaseURL overrides the TMDB API address. Tests only; empty means the
	// real service.
	TMDBBaseURL string
}

// App holds the running services. Close releases them.
type App struct {
	Config   config.Config
	DB       *sql.DB
	Store    *catalog.Store
	Jobs     *jobs.Runner
	Scans    *scan.Manager
	Metadata *metadata.Manager
}

// New creates the data directory, opens the database and applies migrations,
// then wires the catalog, the scanner and the metadata service. It validates
// cfg, so callers need not.
func New(ctx context.Context, cfg config.Config, deps Deps) (*App, error) {
	if err := cfg.Validate(); err != nil {
		return nil, err
	}
	if deps.Engine == nil {
		return nil, errors.New("app: an Engine is required")
	}
	logger := deps.Logger
	if logger == nil {
		logger = slog.Default()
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
	store := catalog.NewStore(database)

	runner := jobs.NewRunner()
	runner.Logger = logger

	scanner := scan.New(store, deps.Engine)
	scanner.Logger = logger

	// The provider is always registered: without a key it answers
	// ErrNotConfigured and the service skips it, so no request is ever made.
	provider := tmdb.New(tmdb.Config{APIKey: cfg.TMDBAPIKey, BaseURL: deps.TMDBBaseURL})
	svc := metadata.NewService(store, []metadata.Provider{provider}, metadata.Config{
		DataDir: cfg.DataDir,
		Logger:  logger,
	})

	return &App{
		Config:   cfg,
		DB:       database,
		Store:    store,
		Jobs:     runner,
		Scans:    scan.NewManager(scanner, runner),
		Metadata: metadata.NewManager(svc, runner),
	}, nil
}

// Close stops running jobs, waits for them, then closes the database.
func (a *App) Close() error {
	a.Jobs.Close()
	return a.DB.Close()
}
