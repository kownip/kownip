package db

import (
	"context"
	"database/sql"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/config"
)

func TestMigrateSQLite(t *testing.T) {
	tests := []struct {
		name string
		dsn  func(t *testing.T) string
	}{
		{
			name: "temp file",
			dsn:  func(t *testing.T) string { return filepath.Join(t.TempDir(), "moss.db") },
		},
		{
			name: "in memory",
			dsn:  func(t *testing.T) string { return ":memory:" },
		},
	}
	names, err := migrationNames()
	if err != nil {
		t.Fatal(err)
	}
	if len(names) == 0 {
		t.Fatal("no embedded migrations")
	}

	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			database, err := Open(config.Config{DBDriver: "sqlite", DBDSN: tc.dsn(t)})
			if err != nil {
				t.Fatal(err)
			}
			defer database.Close()

			ctx := context.Background()
			if err := Migrate(ctx, database); err != nil {
				t.Fatalf("first Migrate: %v", err)
			}
			assertApplied(t, database, names)
			if err := Migrate(ctx, database); err != nil {
				t.Fatalf("second Migrate: %v", err)
			}
			assertApplied(t, database, names)
		})
	}
}

func TestLogoMigrationPreservesImages(t *testing.T) {
	ctx := context.Background()
	database, err := Open(config.Config{DBDriver: "sqlite", DBDSN: ":memory:"})
	if err != nil {
		t.Fatal(err)
	}
	defer database.Close()
	if _, err := database.ExecContext(ctx, createMigrationsTable); err != nil {
		t.Fatal(err)
	}
	names, err := migrationNames()
	if err != nil {
		t.Fatal(err)
	}
	for _, name := range names {
		if name == "0017_logo_images.sql" {
			break
		}
		if err := applyMigration(ctx, database, name, strings.TrimSuffix(name, ".sql")); err != nil {
			t.Fatal(err)
		}
	}
	if _, err := database.ExecContext(ctx, `INSERT INTO images (id, owner_kind, owner_id, kind, file_path, created_at) VALUES ('old', 'movie', 'm1', 'backdrop', 'old.jpg', 1)`); err != nil {
		t.Fatal(err)
	}
	if err := Migrate(ctx, database); err != nil {
		t.Fatal(err)
	}
	if _, err := database.ExecContext(ctx, `INSERT INTO images (id, owner_kind, owner_id, kind, file_path, created_at) VALUES ('new', 'movie', 'm1', 'logo', 'logo.png', 2)`); err != nil {
		t.Fatal(err)
	}
	var count int
	if err := database.QueryRowContext(ctx, `SELECT COUNT(*) FROM images WHERE id IN ('old', 'new')`).Scan(&count); err != nil || count != 2 {
		t.Fatalf("images after migration = %d, %v", count, err)
	}
}

func TestCatalogSchemaSQLite(t *testing.T) {
	ctx := context.Background()
	database, err := Open(config.Config{DBDriver: "sqlite", DBDSN: ":memory:"})
	if err != nil {
		t.Fatal(err)
	}
	defer database.Close()
	if err := Migrate(ctx, database); err != nil {
		t.Fatal(err)
	}

	exec := func(query string, args ...any) error {
		_, err := database.ExecContext(ctx, query, args...)
		return err
	}
	count := func(table string) int {
		t.Helper()
		var n int
		if err := database.QueryRowContext(ctx, "SELECT COUNT(*) FROM "+table).Scan(&n); err != nil {
			t.Fatal(err)
		}
		return n
	}
	mustExec := func(query string, args ...any) {
		t.Helper()
		if err := exec(query, args...); err != nil {
			t.Fatalf("%s: %v", query, err)
		}
	}

	mustExec(`INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES ('lib', 'Films', 'movies', '/m', 1)`)
	mustExec(`INSERT INTO movies (id, library_id, title, sort_title, added_at, updated_at) VALUES ('mov', 'lib', 'Dune', 'dune', 1, 1)`)
	mustExec(`INSERT INTO movie_provider_data (movie_id, provider, fetched_at, payload) VALUES ('mov', 'tmdb', 1, '{}')`)
	mustExec(`INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES ('movie', 'mov', 'tmdb', '438631')`)
	mustExec(`INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES ('movie', 'mov', 'imdb', 'tt1160419')`)
	mustExec(`INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, version, added_at) VALUES ('vf', 'movie', 'mov', 'lib', 'Dune.mkv', 1, 1, 'v1', 1)`)
	mustExec(`INSERT INTO tracks (id, video_file_id, type, number) VALUES ('t1', 'vf', 'audio', 1)`)

	rejected := []struct {
		name  string
		query string
	}{
		{"movie in unknown library", `INSERT INTO movies (id, library_id, title, sort_title, added_at, updated_at) VALUES ('x', 'nope', 'A', 'a', 1, 1)`},
		{"track on unknown file", `INSERT INTO tracks (id, video_file_id, type, number) VALUES ('x', 'nope', 'audio', 1)`},
		{"duplicate track number", `INSERT INTO tracks (id, video_file_id, type, number) VALUES ('t2', 'vf', 'audio', 1)`},
		{"bad track type", `INSERT INTO tracks (id, video_file_id, type, number) VALUES ('t3', 'vf', 'data', 1)`},
		{"duplicate path in library", `INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, version, added_at) VALUES ('vf2', 'movie', 'mov', 'lib', 'Dune.mkv', 1, 1, 'v1', 1)`},
		{"bad library kind", `INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES ('l2', 'X', 'music', '/x', 1)`},
		{"second id from one provider", `INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES ('movie', 'mov', 'tmdb', '1')`},
		{"bad external id owner kind", `INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES ('album', 'mov', 'tmdb', '1')`},
		{"bad match status", `UPDATE movies SET match_status = 'maybe' WHERE id = 'mov'`},
	}
	for _, tc := range rejected {
		if err := exec(tc.query); err == nil {
			t.Errorf("%s: statement was accepted", tc.name)
		}
	}

	// Deleting a video file cascades to its tracks; deleting the movie
	// cascades to provider data; deleting the library cascades to everything
	// that references it.
	mustExec(`DELETE FROM video_files WHERE id = 'vf'`)
	if n := count("tracks"); n != 0 {
		t.Errorf("tracks after file delete = %d, want 0", n)
	}
	mustExec(`DELETE FROM movies WHERE id = 'mov'`)
	if n := count("movie_provider_data"); n != 0 {
		t.Errorf("provider data after movie delete = %d, want 0", n)
	}
	mustExec(`INSERT INTO movies (id, library_id, title, sort_title, added_at, updated_at) VALUES ('m2', 'lib', 'Arrival', 'arrival', 1, 1)`)
	mustExec(`DELETE FROM libraries WHERE id = 'lib'`)
	if n := count("movies"); n != 0 {
		t.Errorf("movies after library delete = %d, want 0", n)
	}
}

func openFileDB(t *testing.T) *sql.DB {
	t.Helper()
	database, err := Open(config.Config{DBDriver: "sqlite", DBDSN: filepath.Join(t.TempDir(), "moss.db")})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { database.Close() })
	if err := Migrate(context.Background(), database); err != nil {
		t.Fatal(err)
	}
	return database
}

const insertLibrary = `INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES (?, 'n', 'movies', '/r', 1)`

func TestSQLiteFileDatabaseSettingsApplyToEveryConnection(t *testing.T) {
	ctx := context.Background()
	database := openFileDB(t)

	// Hold several connections at once so the pool has to open more than one.
	var conns []*sql.Conn
	for i := 0; i < 3; i++ {
		c, err := database.Conn(ctx)
		if err != nil {
			t.Fatal(err)
		}
		defer c.Close()
		conns = append(conns, c)
	}
	for i, c := range conns {
		for pragma, want := range map[string]string{
			"journal_mode": "wal", "foreign_keys": "1", "busy_timeout": "5000",
		} {
			var got string
			if err := c.QueryRowContext(ctx, "PRAGMA "+pragma).Scan(&got); err != nil {
				t.Fatal(err)
			}
			if got != want {
				t.Errorf("connection %d: PRAGMA %s = %q, want %q", i, pragma, got, want)
			}
		}
	}
}

func TestSQLiteWriterCommitsWhileReaderIsMidRead(t *testing.T) {
	ctx := context.Background()
	database := openFileDB(t)
	for _, id := range []string{"a", "b", "c"} {
		if _, err := database.ExecContext(ctx, insertLibrary, id); err != nil {
			t.Fatal(err)
		}
	}

	// A reader that has fetched one row and not finished holds a read lock. In
	// SQLite's default journal mode a writer cannot commit until it is done;
	// in WAL mode it can.
	rows, err := database.QueryContext(ctx, "SELECT id FROM libraries ORDER BY id")
	if err != nil {
		t.Fatal(err)
	}
	defer rows.Close()
	if !rows.Next() {
		t.Fatal("no rows to read")
	}

	written := make(chan error, 1)
	go func() {
		_, err := database.ExecContext(ctx, insertLibrary, "d")
		written <- err
	}()
	select {
	case err := <-written:
		if err != nil {
			t.Errorf("write while a reader is mid-read: %v", err)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("a write blocked behind a reader")
	}

	// The reader's view is unaffected by the new row.
	n := 1
	for rows.Next() {
		n++
	}
	if err := rows.Err(); err != nil || n != 3 {
		t.Errorf("reader saw %d rows, %v; want its snapshot of 3", n, err)
	}
}

func TestSQLiteConcurrentWritersWait(t *testing.T) {
	ctx := context.Background()
	database := openFileDB(t)

	const writers = 16
	var wg sync.WaitGroup
	errs := make(chan error, writers*2)
	for i := 0; i < writers; i++ {
		wg.Add(2)
		go func() { // a plain write
			defer wg.Done()
			_, err := database.ExecContext(ctx, insertLibrary, fmt.Sprintf("plain-%d", i))
			errs <- err
		}()
		go func() { // read, then write, in one transaction
			defer wg.Done()
			errs <- func() error {
				tx, err := database.BeginTx(ctx, nil)
				if err != nil {
					return err
				}
				defer tx.Rollback()
				var n int
				if err := tx.QueryRowContext(ctx, "SELECT COUNT(*) FROM libraries").Scan(&n); err != nil {
					return err
				}
				if _, err := tx.ExecContext(ctx, insertLibrary, fmt.Sprintf("tx-%d", i)); err != nil {
					return err
				}
				return tx.Commit()
			}()
		}()
	}
	wg.Wait()
	close(errs)
	for err := range errs {
		if err != nil {
			t.Errorf("concurrent write failed: %v", err)
		}
	}
	var n int
	if err := database.QueryRowContext(ctx, "SELECT COUNT(*) FROM libraries").Scan(&n); err != nil || n != writers*2 {
		t.Errorf("rows = %d, %v; want %d", n, err, writers*2)
	}
}

func TestSQLiteMemoryDatabaseUsesOneConnection(t *testing.T) {
	database, err := Open(config.Config{DBDriver: "sqlite", DBDSN: ":memory:"})
	if err != nil {
		t.Fatal(err)
	}
	defer database.Close()
	if got := database.Stats().MaxOpenConnections; got != 1 {
		t.Errorf("MaxOpenConnections = %d, want 1", got)
	}
}

func TestOpenRejectsUnknownDriver(t *testing.T) {
	if _, err := Open(config.Config{DBDriver: "mysql", DBDSN: "dsn"}); err == nil {
		t.Fatal("Open accepted an unknown driver")
	}
	if _, err := Open(config.Config{DBDriver: "sqlite"}); err == nil {
		t.Fatal("Open accepted an empty DSN")
	}
}

func TestMigratePostgres(t *testing.T) {
	dsn := os.Getenv("MOSS_TEST_POSTGRES_DSN")
	if dsn == "" {
		t.Skip("MOSS_TEST_POSTGRES_DSN not set")
	}
	database, err := Open(config.Config{DBDriver: "postgres", DBDSN: dsn})
	if err != nil {
		t.Fatal(err)
	}
	defer database.Close()

	ctx := context.Background()
	if err := Migrate(ctx, database); err != nil {
		t.Fatalf("first Migrate: %v", err)
	}
	if err := Migrate(ctx, database); err != nil {
		t.Fatalf("second Migrate: %v", err)
	}
}

func assertApplied(t *testing.T, database *sql.DB, names []string) {
	t.Helper()
	var count int
	if err := database.QueryRowContext(context.Background(),
		"SELECT COUNT(*) FROM schema_migrations").Scan(&count); err != nil {
		t.Fatal(err)
	}
	if count != len(names) {
		t.Fatalf("schema_migrations row count = %d, want %d", count, len(names))
	}
	for _, name := range names {
		version := strings.TrimSuffix(name, ".sql")
		var found int
		if err := database.QueryRowContext(context.Background(),
			"SELECT COUNT(*) FROM schema_migrations WHERE version = ?", version).Scan(&found); err != nil {
			t.Fatal(err)
		}
		if found != 1 {
			t.Errorf("migration %q recorded %d times", version, found)
		}
	}
}
