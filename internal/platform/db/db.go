// Package db opens the moss database and applies embedded schema migrations.
package db

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"strings"
	"time"

	_ "github.com/jackc/pgx/v5/stdlib"
	_ "modernc.org/sqlite"

	"github.com/kownip/moss/internal/platform/config"
)

// Open returns a database handle for cfg.DBDriver ("sqlite" or "postgres").
func Open(cfg config.Config) (*sql.DB, error) {
	if cfg.DBDSN == "" {
		return nil, errors.New("db: empty DSN")
	}

	var driver string
	switch cfg.DBDriver {
	case "sqlite":
		driver = "sqlite"
	case "postgres":
		driver = "pgx"
	default:
		return nil, fmt.Errorf("db: unsupported driver %q", cfg.DBDriver)
	}

	dsn := cfg.DBDSN
	if cfg.DBDriver == "sqlite" {
		dsn = sqliteDSN(dsn)
	}
	database, err := sql.Open(driver, dsn)
	if err != nil {
		return nil, fmt.Errorf("db: open %s: %w", cfg.DBDriver, err)
	}
	if cfg.DBDriver == "sqlite" {
		// One connection keeps :memory: databases consistent and avoids
		// SQLITE_BUSY between pooled writers.
		database.SetMaxOpenConns(1)
	}

	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	if err := database.PingContext(ctx); err != nil {
		_ = database.Close()
		return nil, fmt.Errorf("db: ping %s: %w", cfg.DBDriver, err)
	}
	return database, nil
}

// sqliteDSN turns on foreign key enforcement, which SQLite leaves off by
// default; the schema relies on ON DELETE CASCADE.
func sqliteDSN(dsn string) string {
	sep := "?"
	if strings.Contains(dsn, "?") {
		sep = "&"
	}
	return dsn + sep + "_pragma=foreign_keys(1)"
}
