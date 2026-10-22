package httpx

import (
	"fmt"
	"io"
	"sync/atomic"
	"testing"
	"time"
	"unsafe"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/subtitles"
)

// B3 byte cap tests. The metadata cache stays capped by entry count and, when
// maxBytes is set, by the estimated bytes of its assets (Asset.memBytes). These
// tests use hand-built assets and fake Files, so they need no corpus.

// sizedEntry returns a cache entry whose asset estimates to exactly n bytes:
// the retained moov is the only term.
func sizedEntry(key string, n int) *cacheEntry {
	return &cacheEntry{key: key, asset: &Asset{Moov: make([]byte, n)}}
}

// checkBytes asserts the cache's byte total equals the sum of its live
// entries' estimates, so a missed decrement or a double count fails loudly.
func checkBytes(t *testing.T, c *metaCache) {
	t.Helper()
	var want int64
	for _, el := range c.items {
		want += el.Value.(*cacheEntry).asset.memBytes()
	}
	if c.curBytes != want {
		t.Fatalf("curBytes = %d, want %d (sum over %d live entries)", c.curBytes, want, len(c.items))
	}
}

// TestMemBytesGrowsWithFramesMoovAndCues: each retained part adds its estimated
// cost, and an empty asset costs nothing.
func TestMemBytesGrowsWithFramesMoovAndCues(t *testing.T) {
	if got := (&Asset{}).memBytes(); got != 0 {
		t.Fatalf("empty asset memBytes = %d, want 0", got)
	}

	if got := (&Asset{Moov: make([]byte, 4096)}).memBytes(); got != 4096 {
		t.Fatalf("moov memBytes = %d, want 4096", got)
	}
	if got := (&Asset{Data: make([]byte, 100)}).memBytes(); got != 100 {
		t.Fatalf("data memBytes = %d, want 100", got)
	}
	if got := (&Asset{FrameWindow: make([]byte, 100)}).memBytes(); got != 100 {
		t.Fatalf("frame window memBytes = %d, want 100", got)
	}

	frames := &Asset{Tracks: []media.Track{{Frames: make([]media.Frame, 1000)}}}
	if got, want := frames.memBytes(), 1000*int64(unsafe.Sizeof(media.Frame{})); got != want {
		t.Fatalf("1000 frames memBytes = %d, want %d", got, want)
	}

	extra := &Asset{Tracks: []media.Track{{MediaInfo: media.MediaInfo{ExtraData: make([]byte, 50)}}}}
	if got := extra.memBytes(); got != 50 {
		t.Fatalf("extra data memBytes = %d, want 50", got)
	}

	doc := &subtitles.Doc{
		Header: "WEBVTT",
		Cues:   []subtitles.Cue{{Tail: "abcdef"}, {Tail: "xy"}},
	}
	wantDoc := int64(len("WEBVTT")) + 2*subtitleCueBytes + int64(len("abcdef")+len("xy"))
	if got := (&Asset{Subtitle: doc}).memBytes(); got != wantDoc {
		t.Fatalf("subtitle memBytes = %d, want %d", got, wantDoc)
	}
	if got := (&Asset{SubDocs: map[int]*subtitles.Doc{0: doc}}).memBytes(); got != wantDoc {
		t.Fatalf("embedded subtitle memBytes = %d, want %d", got, wantDoc)
	}
}

// TestByteCapKeepsTotalUnderCap: with a byte cap, inserting many entries keeps
// the total at or under the cap, and the byte total stays exact throughout.
func TestByteCapKeepsTotalUnderCap(t *testing.T) {
	c := newMetaCache(64)
	c.maxBytes = 3500
	for i := 0; i < 10; i++ {
		if !c.insert(sizedEntry(fmt.Sprintf("k%02d", i), 1000)) {
			t.Fatal("insert into an open cache failed")
		}
		if c.curBytes > c.maxBytes && len(c.items) > 1 {
			t.Fatalf("after insert %d: curBytes %d > cap %d with %d entries", i, c.curBytes, c.maxBytes, len(c.items))
		}
		checkBytes(t, c)
	}
	if len(c.items) != 3 {
		t.Fatalf("live entries = %d, want 3 (3 x 1000 B fit under 3500 B)", len(c.items))
	}
}

// TestByteCapEvictsLRUAndKeepsNewest: the byte cap evicts the least recently
// used entry, so a looked-up entry survives and the newest entry is always
// kept.
func TestByteCapEvictsLRUAndKeepsNewest(t *testing.T) {
	c := newMetaCache(64)
	c.maxBytes = 3500
	for _, k := range []string{"k00", "k01", "k02"} {
		c.insert(sizedEntry(k, 1000))
	}
	if _, ok := c.lookup("k00"); !ok { // k00 becomes most recent; k01 is the tail
		t.Fatal("k00 missing before the cap is exceeded")
	}
	c.insert(sizedEntry("k03", 1000)) // 4000 > 3500: evicts k01

	if _, ok := c.items["k01"]; ok {
		t.Fatal("the LRU tail k01 survived the byte cap")
	}
	for _, k := range []string{"k00", "k02", "k03"} {
		if _, ok := c.items[k]; !ok {
			t.Fatalf("%s was evicted; only the LRU tail may go", k)
		}
	}
	checkBytes(t, c)
}

// TestOversizedEntryStaysAlone: one entry above the byte cap is still cached so
// it can be served; the next insert then evicts it, never the newest entry.
func TestOversizedEntryStaysAlone(t *testing.T) {
	c := newMetaCache(64)
	c.maxBytes = 500

	c.insert(sizedEntry("big", 1000))
	if len(c.items) != 1 {
		t.Fatalf("a lone oversized entry was evicted (%d live entries)", len(c.items))
	}
	if c.curBytes != 1000 {
		t.Fatalf("curBytes = %d, want 1000", c.curBytes)
	}

	c.insert(sizedEntry("next", 1000))
	if _, ok := c.items["big"]; ok {
		t.Fatal("the older oversized entry survived a newer insert")
	}
	if _, ok := c.items["next"]; !ok {
		t.Fatal("the newest entry was evicted")
	}
	checkBytes(t, c)
}

// TestZeroByteCapIsEntryCapOnly: maxBytes 0 is unlimited, so only the entry cap
// evicts, whatever the entries weigh.
func TestZeroByteCapIsEntryCapOnly(t *testing.T) {
	c := newMetaCache(64)
	if c.maxBytes != 0 {
		t.Fatalf("default maxBytes = %d, want 0 (unlimited)", c.maxBytes)
	}
	for i := 0; i < 100; i++ {
		c.insert(sizedEntry(fmt.Sprintf("k%03d", i), 1<<20))
	}
	if len(c.items) != 64 {
		t.Fatalf("live entries = %d, want the entry cap 64", len(c.items))
	}
	if c.evictions != 36 {
		t.Fatalf("evictions = %d, want 36 (100 inserts - 64 cap)", c.evictions)
	}
	if c.curBytes != 64<<20 {
		t.Fatalf("curBytes = %d, want %d: the total is tracked even without a cap", c.curBytes, int64(64<<20))
	}
	checkBytes(t, c)
}

// TestCurBytesReturnsToZero: invalidating every key and closing the cache both
// bring the byte total back to zero.
func TestCurBytesReturnsToZero(t *testing.T) {
	t.Run("invalidate all", func(t *testing.T) {
		c := newMetaCache(64)
		c.maxBytes = 1 << 20
		keys := []string{"a", "b", "c", "d", "e"}
		for _, k := range keys {
			c.insert(sizedEntry(k, 1000))
		}
		for _, k := range keys {
			c.invalidate(k)
		}
		if c.curBytes != 0 {
			t.Fatalf("curBytes after invalidating everything = %d, want 0", c.curBytes)
		}
		checkBytes(t, c)
	})

	t.Run("closeAll", func(t *testing.T) {
		c := newMetaCache(64)
		c.maxBytes = 1 << 20
		for _, k := range []string{"a", "b", "c"} {
			c.insert(sizedEntry(k, 1000))
		}
		c.closeAll()
		if c.curBytes != 0 {
			t.Fatalf("curBytes after closeAll = %d, want 0", c.curBytes)
		}
		if len(c.items) != 0 {
			t.Fatalf("closeAll left %d live entries", len(c.items))
		}
	})

	t.Run("closeAllUntil", func(t *testing.T) {
		c := newMetaCache(64)
		c.insert(sizedEntry("a", 1000))
		c.closeAllUntil(time.Now().Add(time.Second))
		if c.curBytes != 0 {
			t.Fatalf("curBytes after closeAllUntil = %d, want 0", c.curBytes)
		}
	})
}

// TestReplacingKeyDoesNotDoubleCount: re-inserting a key retires the old entry
// and counts only the new one, with or without a byte cap.
func TestReplacingKeyDoesNotDoubleCount(t *testing.T) {
	for _, maxBytes := range []int64{0, 1 << 20} {
		c := newMetaCache(64)
		c.maxBytes = maxBytes
		c.insert(sizedEntry("a", 1000))
		c.insert(sizedEntry("a", 2500))
		if c.curBytes != 2500 {
			t.Fatalf("maxBytes %d: curBytes after replacement = %d, want 2500", maxBytes, c.curBytes)
		}
		if len(c.items) != 1 {
			t.Fatalf("maxBytes %d: live entries = %d, want 1", maxBytes, len(c.items))
		}
		checkBytes(t, c)
	}
}

// countedCloseFile is a source.File whose Close is counted. It serves no bytes:
// these tests only observe when the cache closes a handle.
type countedCloseFile struct {
	closes *atomic.Int32
}

func (f *countedCloseFile) ReadAt(p []byte, off int64) (int, error) { return 0, io.EOF }
func (f *countedCloseFile) Close() error                            { f.closes.Add(1); return nil }
func (f *countedCloseFile) Size() int64                             { return 0 }
func (f *countedCloseFile) ModTime() time.Time                      { return time.Time{} }
func (f *countedCloseFile) Version() string                         { return "v1" }

// TestByteEvictionClosesOnlyAfterRelease: a byte-cap eviction of a leased entry
// keeps its File open until the lease is released, and an unleased eviction
// closes at once. This is the lease rule of cache_lease_test.go, driven by the
// byte cap instead of the entry count.
func TestByteEvictionClosesOnlyAfterRelease(t *testing.T) {
	var closes atomic.Int32
	newEnt := func(key string) *cacheEntry {
		ent := sizedEntry(key, 1000)
		ent.file = &countedCloseFile{closes: &closes}
		return ent
	}

	c := newMetaCache(64)
	c.maxBytes = 1500
	old := newEnt("old")
	c.insert(old)
	if !c.acquire(old) {
		t.Fatal("acquire on a live entry failed")
	}

	c.insert(newEnt("new")) // 2000 > 1500: evicts "old", the LRU tail
	if _, ok := c.items["old"]; ok {
		t.Fatal("the byte cap did not evict the LRU tail")
	}
	if n := closes.Load(); n != 0 {
		t.Fatalf("byte eviction closed a leased File (%d closes); it must wait for the release", n)
	}
	c.release(old)
	if n := closes.Load(); n != 1 {
		t.Fatalf("after releasing the evicted entry's lease, closes = %d, want 1", n)
	}

	c.insert(newEnt("newer")) // evicts "new", which has no lease
	if n := closes.Load(); n != 2 {
		t.Fatalf("unleased byte eviction: closes = %d, want 2", n)
	}
	checkBytes(t, c)
}

// TestSetCacheBytesReachesCache: the engine passes the byte cap to the cache,
// clamps a non-positive value to unlimited, and keeps it across SetCacheSize.
func TestSetCacheBytesReachesCache(t *testing.T) {
	e := leaseEngine(t, source.DirSource{Root: t.TempDir()})
	e.SetCacheBytes(123)
	if e.cache.maxBytes != 123 {
		t.Fatalf("maxBytes = %d, want 123", e.cache.maxBytes)
	}
	e.SetCacheSize(8)
	if e.cache.maxBytes != 123 {
		t.Fatalf("SetCacheSize dropped the byte cap: maxBytes = %d, want 123", e.cache.maxBytes)
	}
	e.SetCacheBytes(-5)
	if e.cache.maxBytes != 0 {
		t.Fatalf("negative cap: maxBytes = %d, want 0 (unlimited)", e.cache.maxBytes)
	}
}
