// Package db opens the moss database and applies embedded schema migrations.
package db

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"runtime"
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
		dsn = sqliteDSN(dsn, isMemoryDSN(dsn))
	}
	database, err := sql.Open(driver, dsn)
	if err != nil {
		return nil, fmt.Errorf("db: open %s: %w", cfg.DBDriver, err)
	}
	if cfg.DBDriver == "sqlite" {
		if isMemoryDSN(cfg.DBDSN) {
			// Every connection to :memory: is its own empty database.
			database.SetMaxOpenConns(1)
		} else {
			database.SetMaxOpenConns(sqliteMaxConns())
		}
	}

	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	if err := database.PingContext(ctx); err != nil {
		_ = database.Close()
		return nil, fmt.Errorf("db: ping %s: %w", cfg.DBDriver, err)
	}
	return database, nil
}

func isMemoryDSN(dsn string) bool {
	return strings.HasPrefix(dsn, ":memory:") || strings.HasPrefix(dsn, "file::memory:") ||
		strings.Contains(dsn, "mode=memory")
}

// sqliteMaxConns sizes the pool for file databases: a few readers can run
// alongside the single writer.
func sqliteMaxConns() int {
	return min(max(runtime.NumCPU(), 4), 8)
}

// sqliteDSN applies the settings every connection needs. Foreign keys are off
// by default in SQLite and the schema relies on ON DELETE CASCADE. File
// databases also get WAL, so readers do not block the writer and the writer
// does not block readers; a busy timeout, so a second writer waits instead of
// failing; and immediate transactions, so one that reads and then writes takes
// the write lock up front and cannot fail midway with SQLITE_BUSY_SNAPSHOT.
// WAL needs a local filesystem, and leaves -wal and -shm files beside the
// database that a file-level backup must include (or use VACUUM INTO).
func sqliteDSN(dsn string, memory bool) string {
	params := []string{"_pragma=foreign_keys(1)"}
	if !memory {
		params = append(params,
			"_pragma=journal_mode(WAL)",
			"_pragma=busy_timeout(5000)",
			"_pragma=synchronous(NORMAL)",
			"_txlock=immediate",
		)
	}
	sep := "?"
	if strings.Contains(dsn, "?") {
		sep = "&"
	}
	return dsn + sep + strings.Join(params, "&")
}
