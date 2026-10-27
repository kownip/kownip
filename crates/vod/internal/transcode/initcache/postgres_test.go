// Postgres backend for the shared contract suite. It runs only when
// VOD_TEST_POSTGRES_DSN is set, so the default local run reports it as SKIP.
// lib/pq is a test-only import: the package itself imports no SQL driver.
//
// The suite owns a throwaway schema per run and drops it in t.Cleanup, so a
// shared test database is never left with vod tables behind.

package initcache

import (
	"database/sql"
	"fmt"
	"net/url"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/kownip/vod/internal/indexstore"

	_ "github.com/lib/pq"
)

func newPostgresStore(t *testing.T) *SQL {
	t.Helper()
	dsn := os.Getenv("VOD_TEST_POSTGRES_DSN")
	if dsn == "" {
		t.Skip("set VOD_TEST_POSTGRES_DSN to run the Postgres initcache contract")
	}
	schema := fmt.Sprintf("vod_initcache_test_%d_%d", os.Getpid(), time.Now().UnixNano())
	schemaDSN, err := postgresDSNWithSchema(dsn, schema)
	if err != nil {
		t.Fatalf("VOD_TEST_POSTGRES_DSN: %v", err)
	}
	db, err := sql.Open("postgres", schemaDSN)
	if err != nil {
		t.Fatalf("sql.Open: %v", err)
	}
	db.SetMaxOpenConns(8)
	t.Cleanup(func() {
		if _, err := db.Exec(`DROP SCHEMA IF EXISTS ` + schema + ` CASCADE`); err != nil {
			t.Errorf("drop schema %s: %v", schema, err)
		}
		if err := db.Close(); err != nil {
			t.Errorf("close db: %v", err)
		}
	})
	if _, err := db.Exec(`CREATE SCHEMA ` + schema); err != nil {
		t.Fatalf("create schema %s: %v", schema, err)
	}
	st, err := NewSQL(db, indexstore.Postgres, testSQLConfig())
	if err != nil {
		t.Fatalf("NewSQL(Postgres): %v", err)
	}
	return st
}

// postgresDSNWithSchema makes every pooled connection use schema by putting it
// in the DSN rather than issuing SET on one connection.
func postgresDSNWithSchema(dsn, schema string) (string, error) {
	if strings.HasPrefix(dsn, "postgres://") || strings.HasPrefix(dsn, "postgresql://") {
		u, err := url.Parse(dsn)
		if err != nil {
			return "", err
		}
		q := u.Query()
		q.Set("search_path", schema)
		u.RawQuery = q.Encode()
		return u.String(), nil
	}
	return strings.TrimSpace(dsn) + " search_path=" + schema, nil
}
