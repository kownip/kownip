package store

import (
	"bytes"
	"errors"
	"io"
	"log/slog"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"testing"
)

// backends runs one test body against both storage modes.
var backends = []string{"memory", "disk"}

func eachBackend(t *testing.T, cfg Config, fn func(t *testing.T, c *Cache)) {
	t.Helper()
	for _, storage := range backends {
		t.Run(storage, func(t *testing.T) {
			c := newCache(t, storage, cfg)
			fn(t, c)
		})
	}
}

func newCache(t *testing.T, storage string, cfg Config) *Cache {
	t.Helper()
	cfg.Storage = storage
	if storage == "disk" && cfg.WorkDir == "" {
		cfg.WorkDir = filepath.Join(t.TempDir(), "work")
	}
	if cfg.Logger == nil {
		cfg.Logger = discardLogger()
	}
	c, err := New(cfg)
	if err != nil {
		t.Fatalf("New(%s): %v", storage, err)
	}
	t.Cleanup(func() { _ = c.Close() })
	return c
}

func discardLogger() *slog.Logger {
	return slog.New(slog.NewTextHandler(io.Discard, nil))
}

// strayFiles lists files in a disk stream directory that are not segments: temp
// files a failed upload should have removed. Memory mode has none.
func strayFiles(t *testing.T, c *Cache, stream string) []string {
	t.Helper()
	b, ok := c.be.(*diskBackend)
	if !ok {
		return nil
	}
	entries, err := os.ReadDir(filepath.Join(b.dir, stream))
	if errors.Is(err, os.ErrNotExist) {
		return nil
	}
	if err != nil {
		t.Fatal(err)
	}
	var out []string
	for _, e := range entries {
		if !strings.HasPrefix(e.Name(), "seg-") {
			out = append(out, e.Name())
		}
	}
	return out
}

func listNames(t *testing.T, dir string) []string {
	t.Helper()
	entries, err := os.ReadDir(dir)
	if err != nil {
		t.Fatal(err)
	}
	var names []string
	for _, e := range entries {
		names = append(names, e.Name())
	}
	sort.Strings(names)
	return names
}

func readAll(t *testing.T, s Segment) []byte {
	t.Helper()
	b, err := io.ReadAll(s)
	if err != nil {
		t.Fatal(err)
	}
	return b
}

// errReader yields its data, then fails, as an upload cut off mid-body would.
type errReader struct {
	data []byte
	err  error
}

func (r *errReader) Read(p []byte) (int, error) {
	if len(r.data) > 0 {
		n := copy(p, r.data)
		r.data = r.data[n:]
		return n, nil
	}
	return 0, r.err
}

func TestRoundTrip(t *testing.T) {
	eachBackend(t, Config{}, func(t *testing.T, c *Cache) {
		data := []byte("segment bytes")
		stored, n, err := c.Put("s", 0, bytes.NewReader(data))
		if err != nil || !stored || n != int64(len(data)) {
			t.Fatalf("Put = (%v, %d, %v), want (true, %d, nil)", stored, n, err, len(data))
		}
		if !c.Has("s", 0) {
			t.Fatal("Has(s, 0) = false after Put")
		}
		seg, ok := c.Open("s", 0)
		if !ok {
			t.Fatal("Open(s, 0) = false after Put")
		}
		if seg.Size() != int64(len(data)) {
			t.Fatalf("Size = %d, want %d", seg.Size(), len(data))
		}
		if got := readAll(t, seg); !bytes.Equal(got, data) {
			t.Fatalf("read %q, want %q", got, data)
		}
		if _, err := seg.Seek(0, io.SeekStart); err != nil {
			t.Fatal(err)
		}
		if got := readAll(t, seg); !bytes.Equal(got, data) {
			t.Fatalf("after Seek, read %q, want %q", got, data)
		}
		if err := seg.Close(); err != nil {
			t.Fatal(err)
		}
		if _, ok := c.Open("s", 1); ok {
			t.Fatal("Open of a missing segment succeeded")
		}
		if c.Bytes() != int64(len(data)) {
			t.Fatalf("Bytes = %d, want %d", c.Bytes(), len(data))
		}
	})
}

func TestBadNamesRejected(t *testing.T) {
	c := newCache(t, "memory", Config{})
	for _, tc := range []struct {
		stream string
		k      int
	}{
		{"", 0}, {".", 0}, {"..", 0}, {"a/b", 0}, {`a\b`, 0}, {"a:b", 0}, {".hidden", 0}, {"s", -1},
	} {
		if _, _, err := c.Put(tc.stream, tc.k, strings.NewReader("x")); !errors.Is(err, ErrBadName) {
			t.Errorf("Put(%q, %d) err = %v, want ErrBadName", tc.stream, tc.k, err)
		}
		if _, ok := c.Open(tc.stream, tc.k); ok {
			t.Errorf("Open(%q, %d) succeeded", tc.stream, tc.k)
		}
	}
}

func TestTooLargeStoresNothing(t *testing.T) {
	eachBackend(t, Config{MaxSegment: 8}, func(t *testing.T, c *Cache) {
		_, _, err := c.Put("s", 0, strings.NewReader("123456789"))
		if !errors.Is(err, ErrTooLarge) {
			t.Fatalf("err = %v, want ErrTooLarge", err)
		}
		if c.Has("s", 0) || c.Bytes() != 0 {
			t.Fatal("an oversized upload was stored")
		}
		if stray := strayFiles(t, c, "s"); len(stray) != 0 {
			t.Fatalf("stray files after oversized upload: %v", stray)
		}
	})
}

func TestDuplicatePutKeepsFirst(t *testing.T) {
	eachBackend(t, Config{}, func(t *testing.T, c *Cache) {
		if stored, _, err := c.Put("s", 0, strings.NewReader("first")); err != nil || !stored {
			t.Fatalf("first Put = (%v, %v)", stored, err)
		}
		seg, ok := c.Open("s", 0)
		if !ok {
			t.Fatal("Open failed")
		}
		dup := bytes.NewReader([]byte("second!"))
		stored, n, err := c.Put("s", 0, dup)
		if err != nil || stored || n != 7 {
			t.Fatalf("duplicate Put = (%v, %d, %v), want (false, 7, nil)", stored, n, err)
		}
		if dup.Len() != 0 {
			t.Fatalf("duplicate body not read to the end, %d bytes left", dup.Len())
		}
		if got := readAll(t, seg); string(got) != "first" {
			t.Fatalf("held segment reads %q, want %q", got, "first")
		}
		if err := seg.Close(); err != nil {
			t.Fatal(err)
		}
		again, ok := c.Open("s", 0)
		if !ok {
			t.Fatal("Open after duplicate failed")
		}
		if got := readAll(t, again); string(got) != "first" {
			t.Fatalf("segment after duplicate reads %q, want %q", got, "first")
		}
		_ = again.Close()
	})
}

func TestConcurrentPutFirstWins(t *testing.T) {
	eachBackend(t, Config{}, func(t *testing.T, c *Cache) {
		const writers = 8
		var wg sync.WaitGroup
		var mu sync.Mutex
		winners := []int{}
		for i := 0; i < writers; i++ {
			wg.Add(1)
			go func(i int) {
				defer wg.Done()
				body := bytes.Repeat([]byte{byte('a' + i)}, 1000+i)
				stored, _, err := c.Put("s", 0, bytes.NewReader(body))
				if err != nil {
					t.Errorf("Put %d: %v", i, err)
					return
				}
				if stored {
					mu.Lock()
					winners = append(winners, i)
					mu.Unlock()
				}
			}(i)
		}
		wg.Wait()
		if len(winners) != 1 {
			t.Fatalf("%d writers reported stored, want exactly 1", len(winners))
		}
		seg, ok := c.Open("s", 0)
		if !ok {
			t.Fatal("Open failed")
		}
		want := bytes.Repeat([]byte{byte('a' + winners[0])}, 1000+winners[0])
		if got := readAll(t, seg); !bytes.Equal(got, want) {
			t.Fatalf("stored content is not the winner's body")
		}
		_ = seg.Close()
		if stray := strayFiles(t, c, "s"); len(stray) != 0 {
			t.Fatalf("stray files after concurrent puts: %v", stray)
		}
	})
}

func TestFailedReadStoresNothing(t *testing.T) {
	eachBackend(t, Config{}, func(t *testing.T, c *Cache) {
		r := &errReader{data: []byte("partial"), err: errors.New("connection reset")}
		stored, _, err := c.Put("s", 0, r)
		if err == nil || stored {
			t.Fatalf("Put = (%v, %v), want an error and not stored", stored, err)
		}
		if c.Has("s", 0) {
			t.Fatal("a cut-off upload was stored")
		}
		if stray := strayFiles(t, c, "s"); len(stray) != 0 {
			t.Fatalf("temp file left after a failed read: %v", stray)
		}
	})
}

func TestLRUOrderAndCap(t *testing.T) {
	seg := bytes.Repeat([]byte("x"), 40)
	eachBackend(t, Config{CacheBytes: 100}, func(t *testing.T, c *Cache) {
		c.Put("s", 0, bytes.NewReader(seg))
		c.Put("s", 1, bytes.NewReader(seg))
		// Touching 0 makes 1 the least recently used.
		if s, ok := c.Open("s", 0); ok {
			s.Close()
		}
		c.Put("s", 2, bytes.NewReader(seg)) // 120 bytes: evicts 1
		if c.Has("s", 1) {
			t.Error("LRU tail was not evicted")
		}
		if !c.Has("s", 0) || !c.Has("s", 2) {
			t.Error("recently used segments were evicted")
		}
		if c.Bytes() != 80 {
			t.Errorf("Bytes = %d, want 80", c.Bytes())
		}
	})
}

func TestReferencedNeverEvicted(t *testing.T) {
	seg := bytes.Repeat([]byte("x"), 60)
	eachBackend(t, Config{CacheBytes: 100}, func(t *testing.T, c *Cache) {
		c.Put("s", 0, bytes.NewReader(seg))
		held, ok := c.Open("s", 0)
		if !ok {
			t.Fatal("Open failed")
		}
		// 120 bytes with segment 0 held: the segment that just arrived must
		// survive its own Put (stored=true means Open succeeds), so the cache
		// stays over the cap until the reader lets go.
		if stored, _, err := c.Put("s", 1, bytes.NewReader(seg)); !stored || err != nil {
			t.Fatalf("Put = %v, %v", stored, err)
		}
		if !c.Has("s", 0) {
			t.Fatal("a referenced segment was evicted")
		}
		fresh, ok := c.Open("s", 1)
		if !ok {
			t.Fatal("Open right after a stored Put failed")
		}
		_ = fresh.Close()
		if got := readAll(t, held); len(got) != 60 {
			t.Fatalf("held segment has %d bytes, want 60", len(got))
		}
		_ = held.Close()
		if c.Bytes() != 60 {
			t.Fatalf("Bytes = %d, want 60", c.Bytes())
		}
	})
}

func TestOverCapWhenAllReferenced(t *testing.T) {
	eachBackend(t, Config{CacheBytes: 100}, func(t *testing.T, c *Cache) {
		var logs bytes.Buffer
		c.logger = slog.New(slog.NewTextHandler(&logs, nil))
		fifty := bytes.Repeat([]byte("x"), 50)
		c.Put("s", 0, bytes.NewReader(fifty))
		c.Put("s", 1, bytes.NewReader(fifty))
		a, _ := c.Open("s", 0)
		b, _ := c.Open("s", 1)

		// The cap cannot be lowered through the API. The test sets it directly to
		// reach the state where every stored segment is in use and the cache is
		// over its cap.
		c.mu.Lock()
		c.capBytes = 60
		c.mu.Unlock()

		c.Put("s", 2, bytes.NewReader([]byte("0123456789")))
		c.Put("s", 3, bytes.NewReader([]byte("0123456789")))
		// Segments 0 and 1 are held and segment 3 is protected during its own
		// Put; segment 2 was the unreferenced one and went.
		if c.Bytes() != 110 {
			t.Fatalf("Bytes = %d, want 110: referenced segments must stay", c.Bytes())
		}
		if n := strings.Count(logs.String(), "over cap"); n != 1 {
			t.Fatalf("over-cap logged %d times, want once per crossing", n)
		}

		_ = a.Close()
		if c.Bytes() != 60 {
			t.Fatalf("after release Bytes = %d, want 60", c.Bytes())
		}
		if c.Has("s", 0) || !c.Has("s", 1) {
			t.Fatal("release did not evict the unreferenced segment")
		}
		_ = b.Close()
	})
}

func TestDropStream(t *testing.T) {
	eachBackend(t, Config{}, func(t *testing.T, c *Cache) {
		c.Put("a", 0, strings.NewReader("a0"))
		c.Put("a", 1, strings.NewReader("a1"))
		c.Put("b", 0, strings.NewReader("b0"))
		held, ok := c.Open("a", 0)
		if !ok {
			t.Fatal("Open failed")
		}
		c.DropStream("a")
		if !c.Has("a", 0) {
			t.Error("DropStream removed a referenced segment")
		}
		if c.Has("a", 1) {
			t.Error("DropStream kept an unreferenced segment")
		}
		if !c.Has("b", 0) {
			t.Error("DropStream removed another stream's segment")
		}
		_ = held.Close()
		if !c.Has("a", 0) {
			t.Error("closing a reference evicted a segment that fits under the cap")
		}
		if stored, _, err := c.Put("a", 1, strings.NewReader("a1")); err != nil || !stored {
			t.Errorf("Put after DropStream = (%v, %v)", stored, err)
		}
	})
}

func TestCloseRemovesEverything(t *testing.T) {
	eachBackend(t, Config{}, func(t *testing.T, c *Cache) {
		c.Put("s", 0, strings.NewReader("zero"))
		c.Put("s", 1, strings.NewReader("one"))
		if err := c.Close(); err != nil {
			t.Fatal(err)
		}
		if c.Has("s", 0) || c.Bytes() != 0 {
			t.Fatal("Close kept segments")
		}
		if _, _, err := c.Put("s", 2, strings.NewReader("two")); !errors.Is(err, ErrClosed) {
			t.Fatalf("Put after Close err = %v, want ErrClosed", err)
		}
		if _, ok := c.Open("s", 0); ok {
			t.Fatal("Open after Close succeeded")
		}
		if err := c.Close(); err != nil {
			t.Fatalf("second Close: %v", err)
		}
		if b, ok := c.be.(*diskBackend); ok {
			if names := listNames(t, b.dir); len(names) != 1 || names[0] != markerName {
				t.Fatalf("after Close WorkDir holds %v, want only the marker", names)
			}
		}
	})
}

func TestDiskWorkDirMarkerRules(t *testing.T) {
	cfgFor := func(dir string) Config {
		return Config{Storage: "disk", WorkDir: dir, Logger: discardLogger()}
	}

	t.Run("created with marker", func(t *testing.T) {
		dir := filepath.Join(t.TempDir(), "new", "work")
		c, err := New(cfgFor(dir))
		if err != nil {
			t.Fatal(err)
		}
		defer c.Close()
		if _, err := os.Stat(filepath.Join(dir, markerName)); err != nil {
			t.Fatalf("marker missing: %v", err)
		}
	})

	t.Run("crash leftovers removed, marker kept", func(t *testing.T) {
		dir := t.TempDir()
		if err := os.WriteFile(filepath.Join(dir, markerName), []byte("m"), 0o600); err != nil {
			t.Fatal(err)
		}
		if err := os.MkdirAll(filepath.Join(dir, "old"), 0o700); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(dir, "old", "seg-0.ts"), []byte("x"), 0o600); err != nil {
			t.Fatal(err)
		}
		c, err := New(cfgFor(dir))
		if err != nil {
			t.Fatal(err)
		}
		defer c.Close()
		if names := listNames(t, dir); len(names) != 1 || names[0] != markerName {
			t.Fatalf("after New WorkDir holds %v, want only the marker", names)
		}
	})

	t.Run("foreign non-empty directory refused", func(t *testing.T) {
		dir := t.TempDir()
		foreign := filepath.Join(dir, "user-file.txt")
		if err := os.WriteFile(foreign, []byte("keep me"), 0o600); err != nil {
			t.Fatal(err)
		}
		if _, err := New(cfgFor(dir)); err == nil {
			t.Fatal("New accepted a foreign non-empty directory")
		}
		if _, err := os.Stat(foreign); err != nil {
			t.Fatalf("foreign file was touched: %v", err)
		}
	})

	t.Run("empty existing directory adopted", func(t *testing.T) {
		dir := t.TempDir()
		c, err := New(cfgFor(dir))
		if err != nil {
			t.Fatal(err)
		}
		defer c.Close()
		if _, err := os.Stat(filepath.Join(dir, markerName)); err != nil {
			t.Fatalf("marker not written into adopted directory: %v", err)
		}
	})

	t.Run("file instead of directory refused", func(t *testing.T) {
		path := filepath.Join(t.TempDir(), "afile")
		if err := os.WriteFile(path, []byte("x"), 0o600); err != nil {
			t.Fatal(err)
		}
		if _, err := New(cfgFor(path)); err == nil {
			t.Fatal("New accepted a regular file as WorkDir")
		}
	})
}

func TestDefaultCap(t *testing.T) {
	const gib = 1 << 30
	fake := func(total uint64, ram bool, err error) func(string) (uint64, bool, error) {
		return func(string) (uint64, bool, error) { return total, ram, err }
	}
	disk := func(hook func(string) (uint64, bool, error), cacheBytes int64) int64 {
		t.Helper()
		c, err := New(Config{
			Storage:    "disk",
			WorkDir:    filepath.Join(t.TempDir(), "work"),
			CacheBytes: cacheBytes,
			Logger:     discardLogger(),
			statfs:     hook,
		})
		if err != nil {
			t.Fatal(err)
		}
		defer c.Close()
		return c.capBytes
	}

	cases := []struct {
		name string
		got  int64
		want int64
	}{
		{"disk 1 GiB filesystem gives 256 MiB", disk(fake(gib, false, nil), 0), 256 << 20},
		{"disk 100 GiB filesystem gives 4 GiB", disk(fake(100*gib, false, nil), 0), 4 << 30},
		{"disk statfs failure gives 4 GiB", disk(fake(0, false, errors.New("no")), 0), 4 << 30},
		{"disk explicit cap is used as given", disk(fake(gib, false, nil), 1000), 1000},
	}
	for _, tc := range cases {
		if tc.got != tc.want {
			t.Errorf("%s: cap = %d, want %d", tc.name, tc.got, tc.want)
		}
	}

	mem, err := New(Config{Storage: "memory", Logger: discardLogger()})
	if err != nil {
		t.Fatal(err)
	}
	if mem.capBytes != 512<<20 {
		t.Errorf("memory default cap = %d, want 512 MiB", mem.capBytes)
	}
	mem2, err := New(Config{Storage: "memory", CacheBytes: 7, Logger: discardLogger()})
	if err != nil {
		t.Fatal(err)
	}
	if mem2.capBytes != 7 {
		t.Errorf("memory explicit cap = %d, want 7", mem2.capBytes)
	}
}

func TestStartupLogLine(t *testing.T) {
	cases := []struct {
		name    string
		storage string
		ram     bool
		want    []string
	}{
		{"memory", "memory", false, []string{"storage=memory", `dir=""`, "ram_backed=true", "cap_bytes=536870912"}},
		{"disk on RAM-backed filesystem", "disk", true, []string{"storage=disk", "ram_backed=true", "cap_bytes=268435456"}},
		{"disk on a disk", "disk", false, []string{"storage=disk", "ram_backed=false", "cap_bytes=268435456"}},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			var logs bytes.Buffer
			cfg := Config{
				Storage: tc.storage,
				Logger:  slog.New(slog.NewTextHandler(&logs, nil)),
				statfs: func(string) (uint64, bool, error) {
					return 1 << 30, tc.ram, nil
				},
			}
			if tc.storage == "disk" {
				cfg.WorkDir = filepath.Join(t.TempDir(), "work")
			}
			c, err := New(cfg)
			if err != nil {
				t.Fatal(err)
			}
			defer c.Close()
			line := logs.String()
			if !strings.Contains(line, "transcode segments") {
				t.Fatalf("no startup line in %q", line)
			}
			for _, w := range tc.want {
				if !strings.Contains(line, w) {
					t.Errorf("startup line %q lacks %q", line, w)
				}
			}
		})
	}
}

// A stored Put must be openable: the cache may not evict the segment that its
// own Put just added, even when that segment alone is over the cap.
func TestStoredSegmentIsOpenable(t *testing.T) {
	eachBackend(t, Config{CacheBytes: 100}, func(t *testing.T, c *Cache) {
		big := bytes.Repeat([]byte("y"), 150)
		stored, _, err := c.Put("s", 0, bytes.NewReader(big))
		if err != nil || !stored {
			t.Fatalf("Put = %v, %v", stored, err)
		}
		seg, ok := c.Open("s", 0)
		if !ok {
			t.Fatal("Open after a stored Put failed")
		}
		if got := readAll(t, seg); !bytes.Equal(got, big) {
			t.Fatal("bytes differ")
		}
		_ = seg.Close()
		// The next Put trims the over-cap leftover.
		if _, _, err := c.Put("s", 1, bytes.NewReader([]byte("z"))); err != nil {
			t.Fatal(err)
		}
		if c.Has("s", 0) || !c.Has("s", 1) {
			t.Fatalf("after next Put: Has0=%v Has1=%v", c.Has("s", 0), c.Has("s", 1))
		}
	})
}
