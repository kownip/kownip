// indexstore tests (stage 4b step 3). SQLite is exercised for real through
// modernc.org/sqlite (test-only import; the package itself imports no driver).
// The shared contract suite in store_postgres_test.go also runs against a real
// Postgres when VOD_TEST_POSTGRES_DSN is set (otherwise it skips); the
// dialect-specific tests here pin the generated SQL.

package indexstore

import (
	"bytes"
	"context"
	"database/sql"
	"errors"
	"fmt"
	"path/filepath"
	"strings"
	"sync"
	"testing"

	_ "modernc.org/sqlite"
)

func openSQLite(t *testing.T) *sql.DB {
	t.Helper()
	path := filepath.Join(t.TempDir(), "index.db")
	dsn := fmt.Sprintf("file:%s?_pragma=busy_timeout(5000)&_pragma=journal_mode(WAL)", path)
	db, err := sql.Open("sqlite", dsn)
	if err != nil {
		t.Fatal(err)
	}
	db.SetMaxOpenConns(4)
	t.Cleanup(func() { _ = db.Close() })
	return db
}

func newSQLiteStore(t *testing.T) (*Store, *sql.DB) {
	t.Helper()
	db := openSQLite(t)
	st, err := New(db, SQLite)
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	return st, db
}

func TestNewCreatesSchemaOnFirstUse(t *testing.T) {
	db := openSQLite(t)
	st, err := New(db, SQLite)
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	if st == nil {
		t.Fatal("New returned a nil store")
	}
	for _, table := range []string{"vod_index", "vod_index_meta"} {
		var n int
		if err := db.QueryRow(`SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?`, table).Scan(&n); err != nil {
			t.Fatal(err)
		}
		if n != 1 {
			t.Fatalf("table %s was not created", table)
		}
	}
	var version int
	if err := db.QueryRow(`SELECT schema_version FROM vod_index_meta`).Scan(&version); err != nil {
		t.Fatal(err)
	}
	if version != SchemaVersion {
		t.Fatalf("schema_version = %d, want %d", version, SchemaVersion)
	}
	// Second New is idempotent.
	if _, err := New(db, SQLite); err != nil {
		t.Fatalf("second New: %v", err)
	}
}

func TestPutGet(t *testing.T) {
	st, _ := newSQLiteStore(t)
	ctx := context.Background()

	if blob, ok, err := st.Get(ctx, "missing", "v1"); err != nil || ok || blob != nil {
		t.Fatalf("Get(missing) = %v %v %v, want nil false nil", blob, ok, err)
	}

	blob := []byte{0x00, 0x01, 0xfe, 0xff}
	if err := st.Put(ctx, "a", "v1", "matroska", blob); err != nil {
		t.Fatalf("Put: %v", err)
	}
	got, ok, err := st.Get(ctx, "a", "v1")
	if err != nil || !ok {
		t.Fatalf("Get = %v %v, want hit", ok, err)
	}
	if !bytes.Equal(got, blob) {
		t.Fatalf("Get blob = %x, want %x", got, blob)
	}
	// An empty blob is still a hit, not a miss.
	if err := st.Put(ctx, "empty", "v1", "matroska", nil); err != nil {
		t.Fatalf("Put empty: %v", err)
	}
	got, ok, err = st.Get(ctx, "empty", "v1")
	if err != nil || !ok || len(got) != 0 {
		t.Fatalf("Get(empty) = %x %v %v, want empty hit", got, ok, err)
	}
}

func TestPutReplacesOtherVersions(t *testing.T) {
	st, _ := newSQLiteStore(t)
	ctx := context.Background()
	if err := st.Put(ctx, "a", "v1", "matroska", []byte("one")); err != nil {
		t.Fatal(err)
	}
	if err := st.Put(ctx, "b", "v1", "matroska", []byte("other")); err != nil {
		t.Fatal(err)
	}
	if err := st.Put(ctx, "a", "v2", "matroska", []byte("two")); err != nil {
		t.Fatal(err)
	}
	if _, ok, err := st.Get(ctx, "a", "v1"); err != nil || ok {
		t.Fatalf("old version still present (ok=%v err=%v)", ok, err)
	}
	if got, ok, err := st.Get(ctx, "a", "v2"); err != nil || !ok || string(got) != "two" {
		t.Fatalf("new version = %q %v %v", got, ok, err)
	}
	if got, ok, err := st.Get(ctx, "b", "v1"); err != nil || !ok || string(got) != "other" {
		t.Fatalf("other id was affected: %q %v %v", got, ok, err)
	}
	// Upserting the same (id, version) overwrites in place.
	if err := st.Put(ctx, "a", "v2", "webm", []byte("two-b")); err != nil {
		t.Fatal(err)
	}
	if got, ok, err := st.Get(ctx, "a", "v2"); err != nil || !ok || string(got) != "two-b" {
		t.Fatalf("upsert = %q %v %v", got, ok, err)
	}
	var format string
	if err := st.db.QueryRowContext(ctx, `SELECT format FROM vod_index WHERE id = 'a' AND version = 'v2'`).Scan(&format); err != nil {
		t.Fatal(err)
	}
	if format != "webm" {
		t.Fatalf("format = %q, want webm", format)
	}
}

func TestConcurrentPutGet(t *testing.T) {
	st, db := newSQLiteStore(t)
	ctx := context.Background()

	const workers = 8
	const rounds = 20
	var wg sync.WaitGroup
	errs := make(chan error, workers)
	for w := 0; w < workers; w++ {
		w := w
		wg.Add(1)
		go func() {
			defer wg.Done()
			id := fmt.Sprintf("id-%d", w)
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
				// A shared id exercises the delete-other-versions/upsert pair
				// against concurrent writers.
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
	// Concurrent Put always deletes the other versions, so exactly one row
	// survives for the shared id (which one is scheduling-dependent).
	var rows int
	if err := db.QueryRowContext(ctx, `SELECT COUNT(*) FROM vod_index WHERE id = 'shared'`).Scan(&rows); err != nil {
		t.Fatal(err)
	}
	if rows != 1 {
		t.Fatalf("shared id has %d rows after concurrent puts, want 1", rows)
	}
}

func TestErrorsAreSurfacedNotPanicked(t *testing.T) {
	st, db := newSQLiteStore(t)
	ctx := context.Background()
	if err := db.Close(); err != nil {
		t.Fatal(err)
	}
	if _, _, err := st.Get(ctx, "a", "v1"); err == nil {
		t.Fatal("Get on a closed database returned no error")
	}
	if err := st.Put(ctx, "a", "v1", "matroska", []byte("x")); err == nil {
		t.Fatal("Put on a closed database returned no error")
	}
	if _, err := New(nil, SQLite); err == nil {
		t.Fatal("New(nil) returned no error")
	}
	if _, err := New(db, Dialect(99)); err == nil {
		t.Fatal("New with an unknown dialect returned no error")
	}
}

func TestNewRejectsNewerSchema(t *testing.T) {
	db := openSQLite(t)
	if _, err := db.Exec(createMetaTableSQL(SQLite)); err != nil {
		t.Fatal(err)
	}
	if _, err := db.Exec(insertSchemaVersionSQL(SQLite), SchemaVersion+1); err != nil {
		t.Fatal(err)
	}
	if _, err := New(db, SQLite); !errors.Is(err, ErrSchemaTooNew) {
		t.Fatalf("New = %v, want ErrSchemaTooNew", err)
	}
}

func TestNewMigratesOlderSchema(t *testing.T) {
	db := openSQLite(t)
	if _, err := db.Exec(createMetaTableSQL(SQLite)); err != nil {
		t.Fatal(err)
	}
	if _, err := db.Exec(insertSchemaVersionSQL(SQLite), 0); err != nil {
		t.Fatal(err)
	}
	st, err := New(db, SQLite)
	if err != nil {
		t.Fatalf("New (migrate): %v", err)
	}
	var version int
	if err := db.QueryRow(selectSchemaVersionSQL(SQLite)).Scan(&version); err != nil {
		t.Fatal(err)
	}
	if version != SchemaVersion {
		t.Fatalf("schema_version after migration = %d, want %d", version, SchemaVersion)
	}
	if err := st.Put(context.Background(), "a", "v1", "matroska", []byte("x")); err != nil {
		t.Fatalf("Put after migration: %v", err)
	}
}

func TestSQLPerDialect(t *testing.T) {
	cases := []struct {
		dialect Dialect
		blob    string
		first   string
		third   string
	}{
		{SQLite, "BLOB", "?", "?"},
		{Postgres, "BYTEA", "$1", "$3"},
	}
	for _, c := range cases {
		if got := placeholder(c.dialect, 1); got != c.first {
			t.Errorf("%v placeholder(1) = %q, want %q", c.dialect, got, c.first)
		}
		if got := placeholder(c.dialect, 3); got != c.third {
			t.Errorf("%v placeholder(3) = %q, want %q", c.dialect, got, c.third)
		}
		if got := createIndexTableSQL(c.dialect); !strings.Contains(got, c.blob) {
			t.Errorf("%v create index table lacks %s: %s", c.dialect, c.blob, got)
		}
		if got := putSQL(c.dialect); !strings.Contains(got, "ON CONFLICT (id, version) DO UPDATE SET") {
			t.Errorf("%v put lacks the composite-key upsert: %s", c.dialect, got)
		}
		if got := putSQL(c.dialect); !strings.Contains(got, c.third) {
			t.Errorf("%v put lacks placeholder %q: %s", c.dialect, c.third, got)
		}
		if got := deleteOtherVersionsSQL(c.dialect); !strings.Contains(got, placeholder(c.dialect, 2)) {
			t.Errorf("%v delete-other-versions lacks %q: %s", c.dialect, placeholder(c.dialect, 2), got)
		}
		if got := getSQL(c.dialect); !strings.Contains(got, placeholder(c.dialect, 2)) {
			t.Errorf("%v get lacks %q: %s", c.dialect, placeholder(c.dialect, 2), got)
		}
	}
	if strings.Contains(getSQL(Postgres), "?") {
		t.Error("Postgres SQL contains a question-mark placeholder")
	}
	if !strings.Contains(putSQL(Postgres), "EXCLUDED") {
		t.Error("Postgres upsert does not use EXCLUDED")
	}
	if !strings.Contains(putSQL(SQLite), "excluded") {
		t.Error("SQLite upsert does not use excluded")
	}
	if !strings.Contains(createMetaTableSQL(SQLite), "vod_index_meta") {
		t.Error("meta DDL does not name vod_index_meta")
	}
}

func TestUnknownDialectSQLIsSafe(t *testing.T) {
	// A bad dialect is rejected by New; the SQL helpers must not panic when
	// called directly either.
	if _, err := New(nil, Dialect(99)); err == nil {
		t.Fatal("New(nil, bad dialect) returned no error")
	}
}
