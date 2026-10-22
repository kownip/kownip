package vod_test

// Stage 8 item 2: the final Options set. CacheSize is wired into the metadata
// cache, Logger is a *slog.Logger, and IndexDB requires a valid dialect.

import (
	"bytes"
	"database/sql"
	"log/slog"
	"net/http"
	"strings"
	"sync"
	"testing"

	"github.com/kownip/vod"

	_ "modernc.org/sqlite"
)

// loadCounter counts OnLoad events by ID.
type loadCounter struct {
	mu sync.Mutex
	by map[string]int
}

func newLoadCounter() *loadCounter { return &loadCounter{by: make(map[string]int)} }

func (c *loadCounter) load(ev vod.LoadEvent) {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.by[ev.ID]++
}

func (c *loadCounter) get(id string) int {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.by[id]
}

// TestCacheSizeIsWired proves Options.CacheSize reaches the metadata cache: a
// capacity of one evicts the first item, while the default keeps it.
func TestCacheSizeIsWired(t *testing.T) {
	root := snapshotCorpusDir(t)

	run := func(cacheSize int) *loadCounter {
		lc := newLoadCounter()
		e := newEngine(t, vod.Options{
			Root:      root,
			CacheSize: cacheSize,
			Hooks:     vod.Hooks{OnLoad: lc.load},
		})
		h := e.Handler()
		for _, id := range []string{"avc_aac.mp4", "avc_aac_faststart.mp4", "avc_aac.mp4"} {
			if rec := get(t, h, "/hls/"+id+"/master.m3u8"); rec.Code != http.StatusOK {
				t.Fatalf("GET %s: status = %d", id, rec.Code)
			}
		}
		return lc
	}

	one := run(1)
	if got := one.get("avc_aac.mp4"); got != 2 {
		t.Errorf("CacheSize=1: avc_aac.mp4 loaded %d times, want 2 (evicted then reparsed)", got)
	}

	def := run(0)
	if got := def.get("avc_aac.mp4"); got != 1 {
		t.Errorf("default CacheSize: avc_aac.mp4 loaded %d times, want 1 (stays cached)", got)
	}
}

// TestIndexDBRequiresDialect pins the Options contract: an IndexDB without a
// known dialect is a construction error, before any table is touched.
func TestIndexDBRequiresDialect(t *testing.T) {
	root := snapshotCorpusDir(t)
	db, err := sql.Open("sqlite", ":memory:")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()

	for _, tc := range []struct {
		name    string
		dialect vod.IndexDialect
		ok      bool
	}{
		{"missing", "", false},
		{"unknown", "mysql", false},
		{"sqlite", vod.IndexSQLite, true},
		{"postgres", vod.IndexPostgres, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			_, err := vod.New(vod.Options{Root: root, IndexDB: db, IndexDialect: tc.dialect})
			if tc.ok && err != nil {
				t.Fatalf("New with %s: %v", tc.dialect, err)
			}
			if !tc.ok && err == nil {
				t.Fatalf("New with dialect %q succeeded, want an error", tc.dialect)
			}
		})
	}
}

// TestLoggerIsSlog proves Options.Logger is the *slog.Logger the hook panic
// path uses, and that its message is unchanged.
func TestLoggerIsSlog(t *testing.T) {
	var buf bytes.Buffer
	e := newEngine(t, vod.Options{
		Root:   snapshotCorpusDir(t),
		Logger: slog.New(slog.NewTextHandler(&buf, nil)),
		Hooks:  vod.Hooks{OnRequest: func(vod.RequestEvent) { panic("slog boom") }},
	})
	if rec := get(t, e.Handler(), "/hls/avc_aac.mp4/master.m3u8"); rec.Code != http.StatusOK {
		t.Fatalf("status = %d, want 200", rec.Code)
	}
	if logs := buf.String(); !strings.Contains(logs, "OnRequest hook panic: slog boom") {
		t.Errorf("slog logger did not receive the hook panic:\n%s", logs)
	}
}

// TestNilLoggerIsAccepted keeps the zero value working (slog.Default).
func TestNilLoggerIsAccepted(t *testing.T) {
	e := newEngine(t, vod.Options{Root: snapshotCorpusDir(t)})
	if rec := get(t, e.Handler(), "/hls/avc_aac.mp4/master.m3u8"); rec.Code != http.StatusOK {
		t.Fatalf("status = %d, want 200", rec.Code)
	}
}
