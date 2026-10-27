// Test helpers shared by the initcache tests. The package itself imports no SQL
// driver; SQLite is reached through modernc.org/sqlite as a test-only import,
// the same way internal/indexstore does it.

package initcache

import (
	"database/sql"
	"fmt"
	"io"
	"log/slog"
	"path/filepath"
	"testing"

	"github.com/kownip/vod/internal/indexstore"

	_ "modernc.org/sqlite"
)

// discardLogger keeps the tiers' Debug/Warn lines out of the test output; the
// tests assert behaviour, not log text.
func discardLogger() *slog.Logger {
	return slog.New(slog.NewTextHandler(io.Discard, nil))
}

func testSQLConfig() SQLConfig {
	return SQLConfig{Logger: discardLogger()}
}

// openSQLiteAt opens (and creates) the SQLite database at path with the same
// pragmas internal/indexstore's tests use: a write lock waits for the other
// writer instead of failing, and WAL keeps readers out of the writer's way.
func openSQLiteAt(t *testing.T, path string) *sql.DB {
	t.Helper()
	dsn := fmt.Sprintf("file:%s?_pragma=busy_timeout(5000)&_pragma=journal_mode(WAL)", path)
	db, err := sql.Open("sqlite", dsn)
	if err != nil {
		t.Fatalf("sql.Open: %v", err)
	}
	db.SetMaxOpenConns(4)
	t.Cleanup(func() { _ = db.Close() })
	return db
}

func openSQLite(t *testing.T) *sql.DB {
	t.Helper()
	return openSQLiteAt(t, filepath.Join(t.TempDir(), "init.db"))
}

// newSQLiteStore returns the SQL tier over a fresh SQLite database.
func newSQLiteStore(t *testing.T) *SQL {
	t.Helper()
	st, err := NewSQL(openSQLite(t), indexstore.SQLite, testSQLConfig())
	if err != nil {
		t.Fatalf("NewSQL(SQLite): %v", err)
	}
	return st
}

// countInitRows is the number of rows the SQL tier holds, including rows whose
// created_at is old: it reads the table directly so a sweep that failed to run
// is visible.
func countInitRows(t *testing.T, db *sql.DB) int {
	t.Helper()
	var n int
	if err := db.QueryRow(`SELECT COUNT(*) FROM vod_transcode_init`).Scan(&n); err != nil {
		t.Fatalf("count rows: %v", err)
	}
	return n
}
