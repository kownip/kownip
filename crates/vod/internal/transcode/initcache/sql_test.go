// SQL tier tests. SQLite is exercised for real through modernc.org/sqlite; the
// shared contract suite in contract_test.go also runs the SQL tier against a
// real Postgres when VOD_TEST_POSTGRES_DSN is set. The tests here pin the
// dialect-specific behaviour: schema versioning, the TTL, the row cap and the
// corrupt-row rule.

package initcache

import (
	"context"
	"errors"
	"fmt"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/kownip/vod/internal/indexstore"
)

func TestNewSQLCreatesSchemaOnFirstUse(t *testing.T) {
	db := openSQLite(t)
	st, err := NewSQL(db, indexstore.SQLite, testSQLConfig())
	if err != nil {
		t.Fatalf("NewSQL: %v", err)
	}
	if st == nil {
		t.Fatal("NewSQL returned a nil store")
	}
	for _, table := range []string{"vod_transcode_init", "vod_transcode_init_meta"} {
		var n int
		if err := db.QueryRow(`SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?`, table).Scan(&n); err != nil {
			t.Fatal(err)
		}
		if n != 1 {
			t.Fatalf("table %s was not created", table)
		}
	}
	// The sweep reads by created_at, so the column has to be indexed.
	var n int
	if err := db.QueryRow(`SELECT COUNT(*) FROM sqlite_master
		WHERE type = 'index' AND name = 'vod_transcode_init_created_idx'`).Scan(&n); err != nil {
		t.Fatal(err)
	}
	if n != 1 {
		t.Fatal("created_at index was not created")
	}
	var version int
	if err := db.QueryRow(`SELECT schema_version FROM vod_transcode_init_meta`).Scan(&version); err != nil {
		t.Fatal(err)
	}
	if version != SchemaVersion {
		t.Fatalf("schema_version = %d, want %d", version, SchemaVersion)
	}
	// A second New over the same database is fine (a restart).
	if _, err := NewSQL(db, indexstore.SQLite, testSQLConfig()); err != nil {
		t.Fatalf("second NewSQL: %v", err)
	}
}

func TestNewSQLRejectsNewerSchema(t *testing.T) {
	db := openSQLite(t)
	if _, err := db.Exec(createMetaTableSQL()); err != nil {
		t.Fatal(err)
	}
	if _, err := db.Exec(insertSchemaVersionSQL(indexstore.SQLite), SchemaVersion+1); err != nil {
		t.Fatal(err)
	}
	if _, err := NewSQL(db, indexstore.SQLite, testSQLConfig()); !errors.Is(err, ErrSchemaTooNew) {
		t.Fatalf("NewSQL = %v, want ErrSchemaTooNew", err)
	}
}

func TestNewSQLMigratesOlderSchema(t *testing.T) {
	db := openSQLite(t)
	if _, err := db.Exec(createMetaTableSQL()); err != nil {
		t.Fatal(err)
	}
	if _, err := db.Exec(insertSchemaVersionSQL(indexstore.SQLite), 0); err != nil {
		t.Fatal(err)
	}
	st, err := NewSQL(db, indexstore.SQLite, testSQLConfig())
	if err != nil {
		t.Fatalf("NewSQL (migrate): %v", err)
	}
	var version int
	if err := db.QueryRow(selectSchemaVersionSQL(indexstore.SQLite)).Scan(&version); err != nil {
		t.Fatal(err)
	}
	if version != SchemaVersion {
		t.Fatalf("schema_version after migration = %d, want %d", version, SchemaVersion)
	}
	if _, stored, err := st.Pin(context.Background(), Key{Stream: "migrated"}, []byte("init")); err != nil || !stored {
		t.Fatalf("Pin after migration = stored %v, err %v", stored, err)
	}
}

func TestNewSQLRejectsBadConfig(t *testing.T) {
	db := openSQLite(t)
	if _, err := NewSQL(nil, indexstore.SQLite, testSQLConfig()); err == nil {
		t.Error("NewSQL(nil) returned no error")
	}
	if _, err := NewSQL(db, indexstore.Dialect(99), testSQLConfig()); err == nil {
		t.Error("NewSQL with an unknown dialect returned no error")
	}
	if _, err := NewSQL(db, indexstore.SQLite, SQLConfig{TTL: -time.Second}); err == nil {
		t.Error("NewSQL with a negative TTL returned no error")
	}
	if _, err := NewSQL(db, indexstore.SQLite, SQLConfig{MaxRows: -1}); err == nil {
		t.Error("NewSQL with a negative MaxRows returned no error")
	}
}

func TestSQLTTL(t *testing.T) {
	db := openSQLite(t)
	now := time.Date(2026, 10, 27, 12, 0, 0, 0, time.UTC)
	st, err := NewSQL(db, indexstore.SQLite, SQLConfig{
		TTL:    time.Hour,
		Now:    func() time.Time { return now },
		Logger: discardLogger(),
	})
	if err != nil {
		t.Fatalf("NewSQL: %v", err)
	}
	ctx := context.Background()
	key := Key{Stream: "ttl"}
	if _, stored, err := st.Pin(ctx, key, []byte("init")); err != nil || !stored {
		t.Fatalf("Pin = stored %v, err %v", stored, err)
	}

	now = now.Add(30 * time.Minute)
	if got, ok, err := st.Get(ctx, key); err != nil || !ok || string(got) != "init" {
		t.Fatalf("Get inside the TTL = %q %v %v, want a hit", got, ok, err)
	}

	// 61 minutes after the row was written.
	now = now.Add(31 * time.Minute)
	if _, ok, err := st.Get(ctx, key); err != nil || ok {
		t.Fatalf("Get after the TTL = %v %v, want a miss and no error", ok, err)
	}
	if n := countInitRows(t, db); n != 0 {
		t.Fatalf("expired row was not deleted: %d rows", n)
	}
	// The key is free again: a new run may pin its own init.
	if _, stored, err := st.Pin(ctx, key, []byte("new")); err != nil || !stored {
		t.Fatalf("Pin after expiry = stored %v, err %v", stored, err)
	}
}

func TestSQLSweepAtOpen(t *testing.T) {
	// A restart must not keep rows past the TTL even if no Pin happens before
	// the first Get: the sweep runs once at NewSQL.
	path := filepath.Join(t.TempDir(), "init.db")
	now := time.Date(2026, 10, 27, 12, 0, 0, 0, time.UTC)
	clock := func() time.Time { return now }
	db := openSQLiteAt(t, path)
	first, err := NewSQL(db, indexstore.SQLite, SQLConfig{TTL: time.Hour, Now: clock, Logger: discardLogger()})
	if err != nil {
		t.Fatalf("NewSQL: %v", err)
	}
	if _, _, err := first.Pin(context.Background(), Key{Stream: "old"}, []byte("init")); err != nil {
		t.Fatal(err)
	}
	db.Close()

	now = now.Add(2 * time.Hour)
	db2 := openSQLiteAt(t, path)
	if _, err := NewSQL(db2, indexstore.SQLite, SQLConfig{TTL: time.Hour, Now: clock, Logger: discardLogger()}); err != nil {
		t.Fatalf("NewSQL after restart: %v", err)
	}
	if n := countInitRows(t, db2); n != 0 {
		t.Fatalf("%d expired rows survived NewSQL, want 0", n)
	}
}

func TestSQLMaxRows(t *testing.T) {
	db := openSQLite(t)
	now := time.Date(2026, 10, 27, 12, 0, 0, 0, time.UTC)
	st, err := NewSQL(db, indexstore.SQLite, SQLConfig{
		MaxRows: 3,
		Now:     func() time.Time { return now },
		Logger:  discardLogger(),
	})
	if err != nil {
		t.Fatalf("NewSQL: %v", err)
	}
	ctx := context.Background()
	const rows = 6
	keys := make([]Key, rows)
	for i := range keys {
		keys[i] = Key{Stream: fmt.Sprintf("cap-%d", i)}
		if _, stored, err := st.Pin(ctx, keys[i], []byte(fmt.Sprintf("init-%d", i))); err != nil || !stored {
			t.Fatalf("Pin(%d) = stored %v, err %v", i, stored, err)
		}
		now = now.Add(time.Second)
	}
	if n := countInitRows(t, db); n != 3 {
		t.Fatalf("row cap left %d rows, want 3", n)
	}
	for i, key := range keys {
		_, ok, err := st.Get(ctx, key)
		want := i >= rows-3
		if err != nil {
			t.Fatalf("Get(%d): %v", i, err)
		}
		if ok != want {
			t.Fatalf("Get(%d) = ok %v, want %v (only the newest three survive)", i, ok, want)
		}
	}
}

func TestSQLRowCapKeepsJustPinned(t *testing.T) {
	// With a tied clock the just-pinned row is not necessarily the newest by
	// created_at alone; the cap must still never delete it.
	db := openSQLite(t)
	now := time.Date(2026, 10, 27, 12, 0, 0, 0, time.UTC)
	st, err := NewSQL(db, indexstore.SQLite, SQLConfig{
		MaxRows: 1,
		Now:     func() time.Time { return now },
		Logger:  discardLogger(),
	})
	if err != nil {
		t.Fatalf("NewSQL: %v", err)
	}
	ctx := context.Background()
	first := Key{Stream: "cap-first"}
	second := Key{Stream: "cap-second"}
	if _, _, err := st.Pin(ctx, first, []byte("one")); err != nil {
		t.Fatal(err)
	}
	if _, stored, err := st.Pin(ctx, second, []byte("two")); err != nil || !stored {
		t.Fatalf("Pin(second) = stored %v, err %v", stored, err)
	}
	if got, ok, err := st.Get(ctx, second); err != nil || !ok || string(got) != "two" {
		t.Fatalf("Get(just pinned) = %q %v %v, want a hit", got, ok, err)
	}
	if _, ok, err := st.Get(ctx, first); err != nil || ok {
		t.Fatalf("Get(other) = %v %v, want a miss", ok, err)
	}
}

func TestSQLCorruptRowIsMiss(t *testing.T) {
	db := openSQLite(t)
	now := time.Date(2026, 10, 27, 12, 0, 0, 0, time.UTC)
	st, err := NewSQL(db, indexstore.SQLite, SQLConfig{Now: func() time.Time { return now }, Logger: discardLogger()})
	if err != nil {
		t.Fatalf("NewSQL: %v", err)
	}
	ctx := context.Background()
	key := Key{Stream: "corrupt"}
	// An empty row cannot come from Pin, but another writer or a half-written
	// table can leave one; it is not an init and must read as a miss.
	if _, err := db.Exec(insertSQL(indexstore.SQLite), key.String(), []byte{}, now.UnixNano()); err != nil {
		t.Fatal(err)
	}
	if _, ok, err := st.Get(ctx, key); err != nil || ok {
		t.Fatalf("Get(corrupt) = %v %v, want a miss", ok, err)
	}
	// The corrupt row does not block the first real pin.
	if _, stored, err := st.Pin(ctx, key, []byte("good")); err != nil || !stored {
		t.Fatalf("Pin over a corrupt row = stored %v, err %v", stored, err)
	}
	if got, ok, err := st.Get(ctx, key); err != nil || !ok || string(got) != "good" {
		t.Fatalf("Get after Pin = %q %v %v, want good", got, ok, err)
	}
}

func TestSQLClosedDB(t *testing.T) {
	db := openSQLite(t)
	st, err := NewSQL(db, indexstore.SQLite, testSQLConfig())
	if err != nil {
		t.Fatalf("NewSQL: %v", err)
	}
	if err := db.Close(); err != nil {
		t.Fatal(err)
	}
	ctx := context.Background()
	if _, _, err := st.Get(ctx, Key{Stream: "closed"}); err == nil {
		t.Fatal("Get on a closed database returned no error")
	}
	if _, _, err := st.Pin(ctx, Key{Stream: "closed"}, []byte("init")); err == nil {
		t.Fatal("Pin on a closed database returned no error")
	}
}

func TestSQLPerDialect(t *testing.T) {
	cases := []struct {
		dialect indexstore.Dialect
		blob    string
		first   string
		third   string
	}{
		{indexstore.SQLite, "BLOB", "?", "?"},
		{indexstore.Postgres, "BYTEA", "$1", "$3"},
	}
	for _, c := range cases {
		if got := placeholder(c.dialect, 1); got != c.first {
			t.Errorf("%v placeholder(1) = %q, want %q", c.dialect, got, c.first)
		}
		if got := placeholder(c.dialect, 3); got != c.third {
			t.Errorf("%v placeholder(3) = %q, want %q", c.dialect, got, c.third)
		}
		if got := createInitTableSQL(c.dialect); !strings.Contains(got, c.blob) {
			t.Errorf("%v create table lacks %s: %s", c.dialect, c.blob, got)
		}
		if got := insertSQL(c.dialect); !strings.Contains(got, "ON CONFLICT (key) DO NOTHING") {
			t.Errorf("%v insert is not first-writer-wins: %s", c.dialect, got)
		}
		if got := insertSQL(c.dialect); !strings.Contains(got, c.third) {
			t.Errorf("%v insert lacks placeholder %q: %s", c.dialect, c.third, got)
		}
		if got := getSQL(c.dialect); !strings.Contains(got, c.first) {
			t.Errorf("%v get lacks placeholder %q: %s", c.dialect, c.first, got)
		}
		// The row-cap statement is the one place that binds the same value
		// twice; a parameter count mismatch is a runtime error, not a compile
		// one, so pin it here.
		capSQL := capRowsKeepingSQL(c.dialect)
		args := capRowsKeepingArgs(c.dialect, "keep", 10)
		if c.dialect == indexstore.SQLite && len(args) != strings.Count(capSQL, "?") {
			t.Errorf("sqlite cap binds %d args for %d placeholders: %s",
				len(args), strings.Count(capSQL, "?"), capSQL)
		}
		if c.dialect == indexstore.Postgres && (len(args) != 2 || !strings.Contains(capSQL, "$2")) {
			t.Errorf("postgres cap = %d args, %s", len(args), capSQL)
		}
	}
	if strings.Contains(getSQL(indexstore.Postgres), "?") {
		t.Error("Postgres SQL contains a question-mark placeholder")
	}
}

func TestNewSQLUnknownDialectIsReported(t *testing.T) {
	// A failed New must not leave a usable store behind.
	st, err := NewSQL(openSQLite(t), indexstore.Dialect(99), testSQLConfig())
	if err == nil || st != nil {
		t.Fatalf("NewSQL(bad dialect) = %v %v, want nil and an error", st, err)
	}
	if !errors.Is(err, ErrUnknownDialect) {
		t.Fatalf("NewSQL(bad dialect) error = %v, want ErrUnknownDialect", err)
	}
}
