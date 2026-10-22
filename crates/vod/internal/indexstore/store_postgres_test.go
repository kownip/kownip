// Shared store-contract suite. The SQLite backend runs everywhere; the
// Postgres backend runs only when VOD_TEST_POSTGRES_DSN is set, so the default
// local run reports it as SKIP. Postgres is reached through lib/pq, a
// test-only import: the package itself still imports no driver.
//
// The suite owns a throwaway schema per run and drops it in t.Cleanup, so a
// shared test database is never left with vod tables behind.

package indexstore

import (
	"bytes"
	"context"
	"database/sql"
	"fmt"
	"net/url"
	"os"
	"strings"
	"sync"
	"testing"
	"time"

	_ "github.com/lib/pq"
)

func TestStoreContract(t *testing.T) {
	backends := []struct {
		name    string
		dialect Dialect
		open    func(t *testing.T) (*Store, *sql.DB)
	}{
		{"SQLite", SQLite, openSQLiteContractStore},
		{"Postgres", Postgres, openPostgresContractStore},
	}
	for _, b := range backends {
		b := b
		t.Run(b.name, func(t *testing.T) {
			st, db := b.open(t)
			ctx := context.Background()

			t.Run("schema created on first use", func(t *testing.T) {
				for _, table := range []string{"vod_index", "vod_index_meta"} {
					if !contractTableExists(t, db, b.dialect, table) {
						t.Fatalf("table %s was not created", table)
					}
				}
				var version int
				if err := db.QueryRow(selectSchemaVersionSQL(b.dialect)).Scan(&version); err != nil {
					t.Fatal(err)
				}
				if version != SchemaVersion {
					t.Fatalf("schema_version = %d, want %d", version, SchemaVersion)
				}
				if _, err := New(db, b.dialect); err != nil {
					t.Fatalf("second New: %v", err)
				}
			})

			t.Run("miss then hit, empty blob is a hit", func(t *testing.T) {
				if blob, ok, err := st.Get(ctx, "missing", "v1"); err != nil || ok || blob != nil {
					t.Fatalf("Get(missing) = %v %v %v, want nil false nil", blob, ok, err)
				}
				blob := []byte{0x00, 0x01, 0xfe, 0xff}
				if err := st.Put(ctx, "hit", "v1", "matroska", blob); err != nil {
					t.Fatalf("Put: %v", err)
				}
				got, ok, err := st.Get(ctx, "hit", "v1")
				if err != nil || !ok {
					t.Fatalf("Get = %v %v, want hit", ok, err)
				}
				if !bytes.Equal(got, blob) {
					t.Fatalf("Get blob = %x, want %x", got, blob)
				}
				if err := st.Put(ctx, "empty", "v1", "matroska", nil); err != nil {
					t.Fatalf("Put empty: %v", err)
				}
				got, ok, err = st.Get(ctx, "empty", "v1")
				if err != nil || !ok || len(got) != 0 {
					t.Fatalf("Get(empty) = %x %v %v, want empty hit", got, ok, err)
				}
			})

			t.Run("version mismatch is a miss", func(t *testing.T) {
				if err := st.Put(ctx, "mismatch", "v1", "matroska", []byte("one")); err != nil {
					t.Fatal(err)
				}
				if blob, ok, err := st.Get(ctx, "mismatch", "v2"); err != nil || ok || blob != nil {
					t.Fatalf("Get(other version) = %v %v %v, want a miss", blob, ok, err)
				}
			})

			t.Run("upsert overwrites in place", func(t *testing.T) {
				if err := st.Put(ctx, "upsert", "v1", "matroska", []byte("one")); err != nil {
					t.Fatal(err)
				}
				if err := st.Put(ctx, "upsert", "v1", "webm", []byte("two")); err != nil {
					t.Fatal(err)
				}
				got, ok, err := st.Get(ctx, "upsert", "v1")
				if err != nil || !ok || string(got) != "two" {
					t.Fatalf("Get after upsert = %q %v %v, want two", got, ok, err)
				}
				if format := contractFormat(t, db, b.dialect, "upsert", "v1"); format != "webm" {
					t.Fatalf("format = %q, want webm", format)
				}
			})

			t.Run("new version replaces other versions", func(t *testing.T) {
				if err := st.Put(ctx, "replace", "v1", "matroska", []byte("one")); err != nil {
					t.Fatal(err)
				}
				if err := st.Put(ctx, "other-id", "v1", "matroska", []byte("other")); err != nil {
					t.Fatal(err)
				}
				if err := st.Put(ctx, "replace", "v2", "matroska", []byte("two")); err != nil {
					t.Fatal(err)
				}
				if _, ok, err := st.Get(ctx, "replace", "v1"); err != nil || ok {
					t.Fatalf("old version still present (ok=%v err=%v)", ok, err)
				}
				if got, ok, err := st.Get(ctx, "replace", "v2"); err != nil || !ok || string(got) != "two" {
					t.Fatalf("new version = %q %v %v", got, ok, err)
				}
				if got, ok, err := st.Get(ctx, "other-id", "v1"); err != nil || !ok || string(got) != "other" {
					t.Fatalf("other id was affected: %q %v %v", got, ok, err)
				}
			})

			// The store is a byte store: it does not validate the blob. The
			// "corrupt blob is a miss" rule lives one layer up, in
			// internal/httpx/indexwire.go (DecodeIndex); this assertion pins the
			// contract the caller relies on (bytes come back unchanged).
			t.Run("arbitrary blob bytes round-trip", func(t *testing.T) {
				corrupt := []byte{0xde, 0xad, 0xbe, 0xef, 0x00, 0x01}
				if err := st.Put(ctx, "corrupt", "v1", "matroska", corrupt); err != nil {
					t.Fatal(err)
				}
				got, ok, err := st.Get(ctx, "corrupt", "v1")
				if err != nil || !ok || !bytes.Equal(got, corrupt) {
					t.Fatalf("Get(corrupt) = %x %v %v, want the stored bytes", got, ok, err)
				}
			})

			t.Run("concurrent writers do not error", func(t *testing.T) {
				const workers = 8
				const rounds = 10
				var wg sync.WaitGroup
				errs := make(chan error, workers)
				for w := 0; w < workers; w++ {
					w := w
					wg.Add(1)
					go func() {
						defer wg.Done()
						id := fmt.Sprintf("concurrent-%d", w)
						for r := 0; r < rounds; r++ {
							version := fmt.Sprintf("v-%d", r)
							blob := []byte(fmt.Sprintf("%s/%s", id, version))
							if err := st.Put(ctx, id, version, "matroska", blob); err != nil {
								errs <- fmt.Errorf("worker %d put %s: %w", w, version, err)
								return
							}
							got, ok, err := st.Get(ctx, id, version)
							if err != nil {
								errs <- fmt.Errorf("worker %d get %s: %w", w, version, err)
								return
							}
							if !ok || !bytes.Equal(got, blob) {
								errs <- fmt.Errorf("worker %d get %s = %q ok=%v", w, version, got, ok)
								return
							}
							if err := st.Put(ctx, "shared", version, "matroska", blob); err != nil {
								errs <- fmt.Errorf("worker %d shared put %s: %w", w, version, err)
								return
							}
						}
					}()
				}
				wg.Wait()
				close(errs)
				for err := range errs {
					t.Fatal(err)
				}
				var rows int
				if err := db.QueryRow(`SELECT COUNT(*) FROM vod_index WHERE id = `+placeholder(b.dialect, 1), "shared").Scan(&rows); err != nil {
					t.Fatal(err)
				}
				if rows != 1 {
					t.Fatalf("shared id has %d rows after concurrent puts, want 1", rows)
				}
			})
		})
	}
}

func openSQLiteContractStore(t *testing.T) (*Store, *sql.DB) {
	t.Helper()
	db := openSQLite(t)
	st, err := New(db, SQLite)
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	return st, db
}

func openPostgresContractStore(t *testing.T) (*Store, *sql.DB) {
	t.Helper()
	dsn := os.Getenv("VOD_TEST_POSTGRES_DSN")
	if dsn == "" {
		t.Skip("set VOD_TEST_POSTGRES_DSN to run the Postgres indexstore contract")
	}
	schema := fmt.Sprintf("vod_index_test_%d_%d", os.Getpid(), time.Now().UnixNano())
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
	st, err := New(db, Postgres)
	if err != nil {
		t.Fatalf("New(Postgres): %v", err)
	}
	return st, db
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

func contractTableExists(t *testing.T, db *sql.DB, dialect Dialect, table string) bool {
	t.Helper()
	var n int
	var err error
	if dialect == Postgres {
		err = db.QueryRow(`SELECT COUNT(*) FROM information_schema.tables
			WHERE table_schema = current_schema() AND table_name = $1`, table).Scan(&n)
	} else {
		err = db.QueryRow(`SELECT COUNT(*) FROM sqlite_master
			WHERE type = 'table' AND name = ?`, table).Scan(&n)
	}
	if err != nil {
		t.Fatal(err)
	}
	return n == 1
}

func contractFormat(t *testing.T, db *sql.DB, dialect Dialect, id, version string) string {
	t.Helper()
	query := fmt.Sprintf(`SELECT format FROM vod_index WHERE id = %s AND version = %s`,
		placeholder(dialect, 1), placeholder(dialect, 2))
	var format string
	if err := db.QueryRow(query, id, version).Scan(&format); err != nil {
		t.Fatal(err)
	}
	return format
}
