// Tiered cache tests: memory in front of the database, with the database as an
// optional tier. The shared behaviour is covered by contract_test.go; these
// tests pin the composition rules (restart, fallback, eviction).

package initcache

import (
	"bytes"
	"context"
	"path/filepath"
	"testing"

	"github.com/kownip/vod/internal/indexstore"
)

func TestTieredRestart(t *testing.T) {
	path := filepath.Join(t.TempDir(), "init.db")
	ctx := context.Background()
	key := Key{Stream: "restart", FFmpeg: "8.1", Args: "a"}
	want := []byte("init segment bytes")

	db := openSQLiteAt(t, path)
	sq, err := NewSQL(db, indexstore.SQLite, testSQLConfig())
	if err != nil {
		t.Fatalf("NewSQL: %v", err)
	}
	first := NewTiered(NewMemory(MemoryConfig{}), sq, discardLogger())
	if _, stored, err := first.Pin(ctx, key, want); err != nil || !stored {
		t.Fatalf("Pin = stored %v, err %v", stored, err)
	}
	if err := db.Close(); err != nil {
		t.Fatal(err)
	}

	// A restart: new memory, the same database file.
	mem := NewMemory(MemoryConfig{})
	sq2, err := NewSQL(openSQLiteAt(t, path), indexstore.SQLite, testSQLConfig())
	if err != nil {
		t.Fatalf("NewSQL after restart: %v", err)
	}
	second := NewTiered(mem, sq2, discardLogger())
	got, ok, err := second.Get(ctx, key)
	if err != nil || !ok {
		t.Fatalf("Get after restart = %v %v, want a hit", ok, err)
	}
	if !bytes.Equal(got, want) {
		t.Fatalf("Get after restart = %q, want %q", got, want)
	}
	// The database hit is pinned into memory, so the next lookup is local.
	if cached, ok, err := mem.Get(ctx, key); err != nil || !ok || !bytes.Equal(cached, want) {
		t.Fatalf("memory after a database hit = %q %v %v, want the same init", cached, ok, err)
	}
}

func TestTieredWithoutDB(t *testing.T) {
	ctx := context.Background()
	tiered := NewTiered(NewMemory(MemoryConfig{}), nil, discardLogger())
	key := Key{Stream: "no-db"}
	got, stored, err := tiered.Pin(ctx, key, []byte("init"))
	if err != nil || !stored || string(got) != "init" {
		t.Fatalf("Pin = %q %v %v, want init true nil", got, stored, err)
	}
	if got, ok, err := tiered.Get(ctx, key); err != nil || !ok || string(got) != "init" {
		t.Fatalf("Get = %q %v %v, want a hit", got, ok, err)
	}
	// Nothing was persisted: a fresh tiered cache has to generate the init.
	if _, ok, err := NewTiered(NewMemory(MemoryConfig{}), nil, discardLogger()).Get(ctx, key); err != nil || ok {
		t.Fatalf("Get in a new cache = %v %v, want a miss", ok, err)
	}
}

func TestTieredPinFallsBackOnDBError(t *testing.T) {
	ctx := context.Background()
	db := openSQLite(t)
	sq, err := NewSQL(db, indexstore.SQLite, testSQLConfig())
	if err != nil {
		t.Fatalf("NewSQL: %v", err)
	}
	if err := db.Close(); err != nil {
		t.Fatal(err)
	}
	tiered := NewTiered(NewMemory(MemoryConfig{}), sq, discardLogger())
	key := Key{Stream: "broken-db"}
	if _, stored, err := tiered.Pin(ctx, key, []byte("one")); err != nil || !stored {
		t.Fatalf("Pin with a broken database = stored %v, err %v; the call must fall back to memory", stored, err)
	}
	// The memory tier still decides first-writer-wins.
	pinned, stored, err := tiered.Pin(ctx, key, []byte("two"))
	if err != nil {
		t.Fatalf("second Pin: %v", err)
	}
	if stored {
		t.Fatal("second Pin reported stored=true")
	}
	if string(pinned) != "one" {
		t.Fatalf("second Pin = %q, want the first init", pinned)
	}
}

func TestTieredDBErrorsAreMisses(t *testing.T) {
	ctx := context.Background()
	db := openSQLite(t)
	sq, err := NewSQL(db, indexstore.SQLite, testSQLConfig())
	if err != nil {
		t.Fatalf("NewSQL: %v", err)
	}
	if err := db.Close(); err != nil {
		t.Fatal(err)
	}
	tiered := NewTiered(NewMemory(MemoryConfig{}), sq, discardLogger())
	if init, ok, err := tiered.Get(ctx, Key{Stream: "broken-db"}); err != nil || ok || init != nil {
		t.Fatalf("Get with a broken database = %v %v %v, want a plain miss", init, ok, err)
	}
}

func TestTieredMemoryEvictionReadsDB(t *testing.T) {
	ctx := context.Background()
	sq, err := NewSQL(openSQLite(t), indexstore.SQLite, testSQLConfig())
	if err != nil {
		t.Fatalf("NewSQL: %v", err)
	}
	mem := NewMemory(MemoryConfig{MaxEntries: 2})
	tiered := NewTiered(mem, sq, discardLogger())
	keys := []Key{{Stream: "evict-1"}, {Stream: "evict-2"}, {Stream: "evict-3"}}
	for i, key := range keys {
		if _, _, err := tiered.Pin(ctx, key, []byte{byte(i)}); err != nil {
			t.Fatal(err)
		}
	}
	// The memory tier evicted the oldest entry; the database still has it.
	if _, ok, err := mem.Get(ctx, keys[0]); err != nil || ok {
		t.Fatalf("memory Get(oldest) = %v %v, want a miss", ok, err)
	}
	got, ok, err := tiered.Get(ctx, keys[0])
	if err != nil || !ok {
		t.Fatalf("tiered Get(oldest) = %v %v, want the database hit", ok, err)
	}
	if !bytes.Equal(got, []byte{0}) {
		t.Fatalf("tiered Get(oldest) = %v, want [0]", got)
	}
	if _, ok, err := mem.Get(ctx, keys[0]); err != nil || !ok {
		t.Fatalf("memory was not repopulated from the database: ok %v err %v", ok, err)
	}
}

func TestTieredMemoryOnlyEvictionIsMiss(t *testing.T) {
	ctx := context.Background()
	tiered := NewTiered(NewMemory(MemoryConfig{MaxEntries: 2}), nil, discardLogger())
	keys := []Key{{Stream: "only-1"}, {Stream: "only-2"}, {Stream: "only-3"}}
	for i, key := range keys {
		if _, _, err := tiered.Pin(ctx, key, []byte{byte(i)}); err != nil {
			t.Fatal(err)
		}
	}
	if _, ok, err := tiered.Get(ctx, keys[0]); err != nil || ok {
		t.Fatalf("Get(evicted, no database) = %v %v, want a miss", ok, err)
	}
}

func TestTieredGetPinsDatabaseHitIntoMemory(t *testing.T) {
	ctx := context.Background()
	db := openSQLite(t)
	sq, err := NewSQL(db, indexstore.SQLite, testSQLConfig())
	if err != nil {
		t.Fatalf("NewSQL: %v", err)
	}
	key := Key{Stream: "cold-memory"}
	// Another process (or an earlier run) pinned the init straight into the
	// database; this process starts with an empty memory tier.
	if _, _, err := sq.Pin(ctx, key, []byte("durable")); err != nil {
		t.Fatal(err)
	}
	mem := NewMemory(MemoryConfig{})
	tiered := NewTiered(mem, sq, discardLogger())
	if got, ok, err := tiered.Get(ctx, key); err != nil || !ok || string(got) != "durable" {
		t.Fatalf("Get = %q %v %v, want the durable init", got, ok, err)
	}
	if got, ok, err := mem.Get(ctx, key); err != nil || !ok || string(got) != "durable" {
		t.Fatalf("memory after the hit = %q %v %v, want the durable init", got, ok, err)
	}
}

func TestTieredNilMemory(t *testing.T) {
	// NewTiered is total: a nil memory tier gets the default one instead of a
	// panic on the first call.
	tiered := NewTiered(nil, nil, nil)
	key := Key{Stream: "nil-memory"}
	if _, stored, err := tiered.Pin(context.Background(), key, []byte("init")); err != nil || !stored {
		t.Fatalf("Pin = stored %v, err %v", stored, err)
	}
	if got, ok, err := tiered.Get(context.Background(), key); err != nil || !ok || string(got) != "init" {
		t.Fatalf("Get = %q %v %v, want a hit", got, ok, err)
	}
}
