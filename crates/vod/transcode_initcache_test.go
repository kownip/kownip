package vod

// Wiring tests for the transcode init cache (B6 T10): the memory tier always
// exists, the SQL tier appears exactly when Options.IndexDB is set, that tier
// owns its table, and a database-less engine still builds. They need the
// initcache constructors (branch b6-t10-w1-initcache); on this branch the
// package does not compile them in yet.

import (
	"context"
	"database/sql"
	"fmt"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/indexstore"
	"github.com/kownip/vod/internal/transcode/initcache"

	_ "modernc.org/sqlite"
)

// initCacheTestDB opens a SQLite handle the way a media server would: its own
// driver, its own file, vod imports neither the file nor the driver.
func initCacheTestDB(t *testing.T) *sql.DB {
	t.Helper()
	dsn := fmt.Sprintf("file:%s?_pragma=busy_timeout(5000)&_pragma=journal_mode(WAL)",
		filepath.Join(t.TempDir(), "init.db"))
	db, err := sql.Open("sqlite", dsn)
	if err != nil {
		t.Fatal(err)
	}
	db.SetMaxOpenConns(4)
	t.Cleanup(func() { _ = db.Close() })
	return db
}

// initTableExists reports whether the init cache's own table is there.
func initTableExists(t *testing.T, db *sql.DB) bool {
	t.Helper()
	var name string
	err := db.QueryRowContext(context.Background(),
		`SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'vod_transcode_init'`).Scan(&name)
	if err == sql.ErrNoRows {
		return false
	}
	if err != nil {
		t.Fatalf("sqlite_master: %v", err)
	}
	return name == "vod_transcode_init"
}

// TestNewInitCacheMemoryOnly: with IndexDB nil the cache is the memory tier and
// nothing else; the first init of a key is pinned and a later, different one
// loses. That is the whole library-without-a-database contract.
func TestNewInitCacheMemoryOnly(t *testing.T) {
	st, err := newInitCache(nil, 0, transcodeWiringLogger())
	if err != nil {
		t.Fatalf("newInitCache(nil): %v", err)
	}
	ctx := context.Background()
	key := initcache.Key{Stream: "stream", FFmpeg: "ffmpeg version 8.1", Args: "args"}

	if _, ok, err := st.Get(ctx, key); err != nil || ok {
		t.Fatalf("cold Get = ok %v, err %v; want a miss", ok, err)
	}
	pinned, stored, err := st.Pin(ctx, key, []byte("init-bytes"))
	if err != nil {
		t.Fatalf("Pin: %v", err)
	}
	if !stored || string(pinned) != "init-bytes" {
		t.Errorf("Pin = %q, stored %v; want the bytes and true", pinned, stored)
	}
	got, ok, err := st.Get(ctx, key)
	if err != nil || !ok || string(got) != "init-bytes" {
		t.Errorf("Get = %q, ok %v, err %v; want init-bytes", got, ok, err)
	}
	// First writer wins: a second run that produced other bytes must not
	// replace the pinned init.
	pinned, stored, err = st.Pin(ctx, key, []byte("other-init"))
	if err != nil {
		t.Fatalf("second Pin: %v", err)
	}
	if stored || string(pinned) != "init-bytes" {
		t.Errorf("second Pin stored %v, pinned %q; want false and the first bytes", stored, pinned)
	}
}

// TestNewInitCacheSQLiteTier: IndexDB adds the database tier, whose table is
// created by the constructor, and the first init survives a new cache over the
// same database (a restart).
func TestNewInitCacheSQLiteTier(t *testing.T) {
	db := initCacheTestDB(t)
	st, err := newInitCache(db, indexstore.SQLite, transcodeWiringLogger())
	if err != nil {
		t.Fatalf("newInitCache(SQLite): %v", err)
	}
	if !initTableExists(t, db) {
		t.Fatal("vod_transcode_init does not exist after newInitCache")
	}
	ctx := context.Background()
	key := initcache.Key{Stream: "stream", FFmpeg: "ffmpeg version 8.1", Args: "args"}
	if _, stored, err := st.Pin(ctx, key, []byte("init-bytes")); err != nil || !stored {
		t.Fatalf("Pin = stored %v, err %v", stored, err)
	}

	restarted, err := newInitCache(db, indexstore.SQLite, transcodeWiringLogger())
	if err != nil {
		t.Fatalf("newInitCache (restart): %v", err)
	}
	got, ok, err := restarted.Get(ctx, key)
	if err != nil || !ok || string(got) != "init-bytes" {
		t.Errorf("Get after restart = %q, ok %v, err %v; want the pinned init", got, ok, err)
	}
}

// TestNewTranscodeInitCacheWiring builds a real engine twice: without IndexDB it
// is memory only, with IndexDB the table exists before the first request. The
// engine needs ffmpeg because the cache is part of the transcode stack.
func TestNewTranscodeInitCacheWiring(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not installed")
	}
	dir := probeCorpusDir(t)

	noDB, err := New(Options{
		Root:      dir,
		Logger:    transcodeWiringLogger(),
		Transcode: TranscodeOptions{FFmpegPath: ffmpeg, Storage: StorageMemory},
	})
	if err != nil {
		t.Fatalf("New without IndexDB: %v", err)
	}
	if err := noDB.Close(); err != nil {
		t.Errorf("Close: %v", err)
	}

	db := initCacheTestDB(t)
	withDB, err := New(Options{
		Root:         dir,
		Logger:       transcodeWiringLogger(),
		IndexDB:      db,
		IndexDialect: IndexSQLite,
		Transcode:    TranscodeOptions{FFmpegPath: ffmpeg, Storage: StorageMemory},
	})
	if err != nil {
		t.Fatalf("New with IndexDB: %v", err)
	}
	defer withDB.Close()
	if !initTableExists(t, db) {
		t.Error("an engine with transcoding and IndexDB did not create vod_transcode_init")
	}
}

// TestNewTranscodeBadDialect: IndexDB without a usable dialect is a New error
// before anything is allocated, the same rule the MKV index follows.
func TestNewTranscodeBadDialect(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not installed")
	}
	_, err = New(Options{
		Root:         probeCorpusDir(t),
		Logger:       transcodeWiringLogger(),
		IndexDB:      initCacheTestDB(t),
		IndexDialect: IndexDialect("oracle"),
		Transcode:    TranscodeOptions{FFmpegPath: ffmpeg, Storage: StorageMemory},
	})
	if err == nil {
		t.Fatal("New with an unknown IndexDialect returned no error")
	}
	if !strings.Contains(err.Error(), "IndexDialect") {
		t.Errorf("error = %v, want the IndexDialect requirement", err)
	}
}
