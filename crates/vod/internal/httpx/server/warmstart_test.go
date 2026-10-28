package server

// Task B4a, part 1 (warm start): after a restart, sub-t<N>.ass and
// attachment-<N> serve the same bytes as before it. The first engine stores the
// index blob on its cold parse; a second engine, over a reopened database file,
// loads the blob (a store hit, no parse) and must rebuild the same document.
// The fixtures are muxed by ffmpeg; the test skips when ffmpeg is missing.

import (
	"bytes"
	"context"
	"database/sql"
	"fmt"
	"net/http"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/indexstore"
	"github.com/kownip/vod/internal/source"

	_ "modernc.org/sqlite"
)

// countingIndex counts the writes the engine makes to its store, so a warm
// start that parsed again and wrote back would show.
type countingIndex struct {
	httpx.IndexStore
	puts atomic.Int64
}

func (c *countingIndex) Put(ctx context.Context, id, version, format string, blob []byte) error {
	c.puts.Add(1)
	return c.IndexStore.Put(ctx, id, version, format, blob)
}

// openIndexDB opens the index database at path the way the server does (WAL,
// busy timeout) and returns a store over it.
func openIndexDB(t *testing.T, path string) (*sql.DB, *countingIndex) {
	t.Helper()
	dsn := fmt.Sprintf("file:%s?_pragma=busy_timeout(5000)&_pragma=journal_mode(WAL)", path)
	db, err := sql.Open("sqlite", dsn)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = db.Close() })
	st, err := indexstore.New(db, indexstore.SQLite)
	if err != nil {
		t.Fatal(err)
	}
	return db, &countingIndex{IndexStore: st}
}

// startEngine builds an engine over dir that stores its index in st.
func startEngine(t *testing.T, dir string, st httpx.IndexStore) *httpx.Engine {
	t.Helper()
	engine, err := httpx.NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	engine.SetIndexStore(st)
	return engine
}

// warmTargets are the bytes the restart must reproduce: the ASS track of
// subs.mkv and the first attachment of att.mkv, under every prefix.
func warmTargets() []string {
	var out []string
	for _, prefix := range attachmentPrefixes {
		out = append(out,
			"/"+prefix+"/subs.mkv/sub-t2.ass",
			"/"+prefix+"/att.mkv/attachment-0",
		)
	}
	return out
}

func TestWarmStartServesSameASSAndAttachments(t *testing.T) {
	dir := subsFixture(t)
	dbPath := filepath.Join(t.TempDir(), "index.db")
	font := attachmentFont()

	// First process: every request is a cold parse, which stores the blobs.
	db1, st1 := openIndexDB(t, dbPath)
	e1 := startEngine(t, dir, st1)
	rig1 := newRigOver(e1)
	before := map[string][]byte{}
	for _, target := range warmTargets() {
		rec := rig1.serve(http.MethodGet, target, "")
		if rec.Code != http.StatusOK {
			t.Fatalf("before restart %s: status %d: %s", target, rec.Code, rec.Body.String())
		}
		before[target] = append([]byte(nil), rec.Body.Bytes()...)
	}
	if hits, misses := e1.IndexStats(); hits != 0 || misses != 2 {
		t.Fatalf("cold hits/misses = %d/%d, want 0/2 (subs.mkv and att.mkv)", hits, misses)
	}
	e1.FlushIndexWrites()
	if st1.puts.Load() != 2 {
		t.Fatalf("puts before restart = %d, want 2", st1.puts.Load())
	}
	if err := e1.Close(); err != nil {
		t.Fatal(err)
	}
	if err := db1.Close(); err != nil {
		t.Fatal(err)
	}

	// Second process: a fresh engine and store over the same database file.
	_, st2 := openIndexDB(t, dbPath)
	e2 := startEngine(t, dir, st2)
	t.Cleanup(func() { _ = e2.Close() })
	rig2 := newRigOver(e2)
	for _, target := range warmTargets() {
		rec := rig2.serve(http.MethodGet, target, "")
		if rec.Code != http.StatusOK {
			t.Fatalf("after restart %s: status %d: %s", target, rec.Code, rec.Body.String())
		}
		if !bytes.Equal(rec.Body.Bytes(), before[target]) {
			t.Errorf("after restart %s: body differs from before the restart (%d vs %d bytes)",
				target, rec.Body.Len(), len(before[target]))
		}
		if strings.Contains(target, "attachment-") && !bytes.Equal(rec.Body.Bytes(), font) {
			t.Errorf("after restart %s: body is not the font payload", target)
		}
		if strings.HasSuffix(target, ".ass") && strings.Count(rec.Body.String(), "\nDialogue:") != 3 {
			t.Errorf("after restart %s: want 3 Dialogue lines, got:\n%s", target, rec.Body.String())
		}
	}
	if hits, misses := e2.IndexStats(); hits != 2 || misses != 0 {
		t.Fatalf("warm hits/misses = %d/%d, want 2/0: the blobs were not loaded from the store", hits, misses)
	}
	e2.FlushIndexWrites()
	if st2.puts.Load() != 0 {
		t.Fatalf("warm start wrote %d blobs back, want 0", st2.puts.Load())
	}
}

// TestWarmStartServesSamePGS is the B4b counterpart for sub-t<N>.sup: the block
// table in the index blob is enough to rebuild the stream, so a second engine
// over the same database serves byte-identical .sup with a store hit and no
// parse. The fixture is the corpus file (make -C tests corpus).
func TestWarmStartServesSamePGS(t *testing.T) {
	dir := pgsCorpusDir(t)
	dbPath := filepath.Join(t.TempDir(), "index.db")
	target := "/dash/" + pgsFixture + "/sub-t1.sup"

	db1, st1 := openIndexDB(t, dbPath)
	e1 := startEngine(t, dir, st1)
	rig1 := newRigOver(e1)
	rec := rig1.serve(http.MethodGet, target, "")
	if rec.Code != http.StatusOK {
		t.Fatalf("before restart %s: status %d: %s", target, rec.Code, rec.Body.String())
	}
	before := append([]byte(nil), rec.Body.Bytes()...)
	if n := len(parseSUP(t, before)); n != 24 {
		t.Fatalf("cold .sup has %d segments, want 24", n)
	}
	e1.FlushIndexWrites()
	if st1.puts.Load() != 1 {
		t.Fatalf("puts before restart = %d, want 1", st1.puts.Load())
	}
	if err := e1.Close(); err != nil {
		t.Fatal(err)
	}
	if err := db1.Close(); err != nil {
		t.Fatal(err)
	}

	_, st2 := openIndexDB(t, dbPath)
	e2 := startEngine(t, dir, st2)
	t.Cleanup(func() { _ = e2.Close() })
	rig2 := newRigOver(e2)
	rec = rig2.serve(http.MethodGet, target, "")
	if rec.Code != http.StatusOK {
		t.Fatalf("after restart %s: status %d: %s", target, rec.Code, rec.Body.String())
	}
	if !bytes.Equal(rec.Body.Bytes(), before) {
		t.Errorf("after restart %s: body differs (%d vs %d bytes)",
			target, rec.Body.Len(), len(before))
	}
	if hits, misses := e2.IndexStats(); hits != 1 || misses != 0 {
		t.Fatalf("warm hits/misses = %d/%d, want 1/0", hits, misses)
	}
	e2.FlushIndexWrites()
	if st2.puts.Load() != 0 {
		t.Fatalf("warm start wrote %d blobs back, want 0", st2.puts.Load())
	}
}
