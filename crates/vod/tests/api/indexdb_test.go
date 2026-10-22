package vod_test

// Stage 8 item 5: Options.IndexDB wires the persistent MKV index into the
// engine: a cold parse saves it, a second Engine over the same database hits it
// (LoadEvent.Source "index"), and a corrupt blob is a miss, never an error.

import (
	"database/sql"
	"fmt"
	"net/http"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/kownip/vod"

	_ "modernc.org/sqlite"
)

func indexTestDB(t *testing.T) *sql.DB {
	t.Helper()
	dsn := fmt.Sprintf("file:%s?_pragma=busy_timeout(5000)&_pragma=journal_mode(WAL)",
		filepath.Join(t.TempDir(), "index.db"))
	db, err := sql.Open("sqlite", dsn)
	if err != nil {
		t.Fatal(err)
	}
	db.SetMaxOpenConns(4)
	t.Cleanup(func() { _ = db.Close() })
	return db
}

// indexCorpusDir copies one MKV into a fresh root so the test controls the
// item ID and its Version.
func indexCorpusDir(t *testing.T) string {
	t.Helper()
	root := t.TempDir()
	data, err := os.ReadFile(filepath.Join(snapshotCorpusDir(t), "avc_aac.mkv"))
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(root, "media.mkv"), data, 0o600); err != nil {
		t.Fatal(err)
	}
	return root
}

func waitLoad(t *testing.T, ch <-chan vod.LoadEvent) vod.LoadEvent {
	t.Helper()
	select {
	case ev := <-ch:
		return ev
	case <-time.After(15 * time.Second):
		t.Fatal("no load event")
		return vod.LoadEvent{}
	}
}

func TestIndexDBWiring(t *testing.T) {
	db := indexTestDB(t)
	root := indexCorpusDir(t)

	newIndexed := func() (*vod.Engine, <-chan vod.LoadEvent) {
		ch := make(chan vod.LoadEvent, 8)
		e := newEngine(t, vod.Options{
			Root:         root,
			IndexDB:      db,
			IndexDialect: vod.IndexSQLite,
			Hooks:        vod.Hooks{OnLoad: func(ev vod.LoadEvent) { ch <- ev }},
		})
		return e, ch
	}

	// Cold: parse the MKV and save its index; the event fires after the save.
	cold, coldLoads := newIndexed()
	if rec := get(t, cold.Handler(), "/hls/media.mkv/master.m3u8"); rec.Code != http.StatusOK {
		t.Fatalf("cold status = %d", rec.Code)
	}
	ev := waitLoad(t, coldLoads)
	if ev.Source != "parse" {
		t.Errorf("cold load Source = %q, want parse", ev.Source)
	}
	if !ev.IndexSaved {
		t.Error("cold MKV load did not save an index")
	}

	// A second Engine over the same DB serves from the index.
	warm, warmLoads := newIndexed()
	if rec := get(t, warm.Handler(), "/hls/media.mkv/master.m3u8"); rec.Code != http.StatusOK {
		t.Fatalf("warm status = %d", rec.Code)
	}
	ev = waitLoad(t, warmLoads)
	if ev.Source != "index" {
		t.Errorf("second Engine load Source = %q, want index", ev.Source)
	}
	if ev.IndexSaved {
		t.Error("index hit reported IndexSaved")
	}

	// A bad blob is a miss: the engine reparses and rewrites the index.
	var version string
	if err := db.QueryRow(`SELECT version FROM vod_index WHERE id = ?`, "media.mkv").Scan(&version); err != nil {
		t.Fatalf("no index row: %v", err)
	}
	if _, err := db.Exec(`UPDATE vod_index SET blob = ? WHERE id = ? AND version = ?`,
		[]byte("not an index blob"), "media.mkv", version); err != nil {
		t.Fatal(err)
	}
	repaired, repairedLoads := newIndexed()
	if rec := get(t, repaired.Handler(), "/hls/media.mkv/master.m3u8"); rec.Code != http.StatusOK {
		t.Fatalf("bad-blob status = %d", rec.Code)
	}
	ev = waitLoad(t, repairedLoads)
	if ev.Source != "parse" {
		t.Errorf("bad-blob load Source = %q, want parse (a miss)", ev.Source)
	}
	if !ev.IndexSaved {
		t.Error("bad-blob load did not repair the index")
	}
}
