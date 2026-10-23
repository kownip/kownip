// Package dbtest gives tests a migrated database. By default that is a fresh
// in-memory SQLite database. Set MOSS_TEST_POSTGRES_DSN to run the same tests
// against Postgres instead: each test gets its own schema, dropped when the
// test ends, so tests do not see each other's rows.
package dbtest

import (
	"context"
	"crypto/rand"
	"database/sql"
	"encoding/hex"
	"net/url"
	"os"
	"strings"
	"testing"

	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/db"
)

// EnvPostgresDSN names the Postgres server the suite runs against. It must
// allow CREATE SCHEMA and DROP SCHEMA for the given user.
const EnvPostgresDSN = "MOSS_TEST_POSTGRES_DSN"

// Open returns a database with the current schema applied. The database is
// closed, and any Postgres schema it used is dropped, when t ends.
func Open(t testing.TB) *sql.DB {
	t.Helper()
	dsn := os.Getenv(EnvPostgresDSN)
	if dsn == "" {
		return openSQLite(t)
	}
	return openPostgres(t, dsn)
}

func openSQLite(t testing.TB) *sql.DB {
	t.Helper()
	database, err := db.Open(config.Config{DBDriver: "sqlite", DBDSN: ":memory:"})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { database.Close() })
	if err := db.Migrate(context.Background(), database); err != nil {
		t.Fatal(err)
	}
	return database
}

func openPostgres(t testing.TB, dsn string) *sql.DB {
	t.Helper()
	ctx := context.Background()
	schema := newSchemaName(t)

	admin, err := db.Open(config.Config{DBDriver: "postgres", DBDSN: dsn})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { admin.Close() })
	if _, err := admin.ExecContext(ctx, "CREATE SCHEMA "+schema); err != nil {
		t.Fatalf("create schema: %v", err)
	}
	t.Cleanup(func() {
		if _, err := admin.ExecContext(context.Background(), "DROP SCHEMA "+schema+" CASCADE"); err != nil {
			t.Errorf("drop schema %s: %v", schema, err)
		}
	})

	// Every connection in the pool starts with the test's schema first on the
	// search path, so unqualified table names in migrations and queries land
	// there.
	database, err := db.Open(config.Config{DBDriver: "postgres", DBDSN: withSearchPath(t, dsn, schema)})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { database.Close() })
	if err := db.Migrate(ctx, database); err != nil {
		t.Fatal(err)
	}
	return database
}

// newSchemaName returns a schema name unique to this test run. The test name
// is kept for debugging; it is folded to lowercase letters, digits and
// underscores so the name needs no quoting.
func newSchemaName(t testing.TB) string {
	var b [6]byte
	if _, err := rand.Read(b[:]); err != nil {
		t.Fatal(err)
	}
	var name strings.Builder
	for _, r := range strings.ToLower(t.Name()) {
		if name.Len() == 20 {
			break
		}
		if r >= 'a' && r <= 'z' || r >= '0' && r <= '9' {
			name.WriteRune(r)
		} else {
			name.WriteByte('_')
		}
	}
	return "moss_t_" + name.String() + "_" + hex.EncodeToString(b[:])
}

// withSearchPath adds search_path to a postgres:// URL or a key=value DSN.
func withSearchPath(t testing.TB, dsn, schema string) string {
	t.Helper()
	if !strings.HasPrefix(dsn, "postgres://") && !strings.HasPrefix(dsn, "postgresql://") {
		return dsn + " search_path=" + schema
	}
	u, err := url.Parse(dsn)
	if err != nil {
		t.Fatalf("%s: %v", EnvPostgresDSN, err)
	}
	q := u.Query()
	q.Set("search_path", schema)
	u.RawQuery = q.Encode()
	return u.String()
}
