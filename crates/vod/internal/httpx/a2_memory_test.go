// Task A2: the cold MKV parse must allocate O(window), not O(file).
//
// Before this task parseMKVAsset read the whole Cues-selected cluster region
// into one buffer: gap-verification C9 measured ~577 MiB peak RSS for a 277
// MiB file, and a 20 GB remux would try to allocate ~40 GB. The streaming
// parser keeps one fixed window (internal/mkv readWindowChunk) and reuses it,
// so the total allocated during a Probe stays far below the file size even
// though every cluster byte is examined.
//
// The assertion uses runtime.MemStats.TotalAlloc (every byte allocated, not
// live memory): a per-window allocation would show up as ~file size here even
// though the live set stays small.
package httpx

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"testing"
	"time"

	"github.com/kownip/vod/internal/source"
)

// generateBigMKV renders a Matroska fixture large enough for the 25% bound to
// be meaningful (~70 MiB measured with these settings). Small clusters
// (-cluster_size_limit 64k) exercise many window boundaries.
func generateBigMKV(t *testing.T, dir string) (int64, bool) {
	t.Helper()
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skipf("ffmpeg not on PATH: %v", err)
	}
	path := filepath.Join(dir, "big.mkv")
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, ffmpeg, "-nostdin", "-v", "error",
		"-f", "lavfi", "-i", "testsrc2=duration=40:size=1280x720:rate=30",
		"-f", "lavfi", "-i", "sine=duration=40",
		"-c:v", "libx264", "-preset", "ultrafast", "-crf", "10",
		"-c:a", "aac", "-b:a", "128k", "-shortest",
		"-cluster_size_limit", "64k", "-cluster_time_limit", "500", path)
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Skipf("ffmpeg fixture generation failed: %v\n%s", err, out)
	}
	fi, err := os.Stat(path)
	if err != nil {
		t.Fatalf("stat generated fixture: %v", err)
	}
	return fi.Size(), true
}

// TestA2ColdMKVParseIsBounded is the A2 memory gate: a cold Probe of a ~70 MiB
// multi-cluster MKV must allocate less than 25% of the file size. Measured
// before the change the whole window was allocated (plus the read buffer), so
// this test fails at ~200% of the file; with the streaming window it stays at
// roughly one 8 MiB window plus the frame tables.
func TestA2ColdMKVParseIsBounded(t *testing.T) {
	dir := t.TempDir()
	size, _ := generateBigMKV(t, dir)
	if size < 48<<20 {
		t.Skipf("generated fixture is %d bytes; need >= 48 MiB for a meaningful 25%% bound", size)
	}

	engine, err := NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	defer engine.Close()

	runtime.GC()
	var before, after runtime.MemStats
	runtime.ReadMemStats(&before)
	asset, _, err := engine.ProbeAsset(context.Background(), "big.mkv")
	runtime.ReadMemStats(&after)
	if err != nil {
		t.Fatalf("ProbeAsset: %v", err)
	}

	allocated := after.TotalAlloc - before.TotalAlloc
	limit := uint64(size) / 4
	frames := 0
	for i := range asset.Tracks {
		frames += len(asset.Tracks[i].Frames)
	}
	t.Logf("file=%d bytes frames=%d total_alloc_delta=%d limit=%d (%.1f%% of file)",
		size, frames, allocated, limit, 100*float64(allocated)/float64(size))
	if allocated >= limit {
		t.Fatalf("cold parse allocated %d bytes for a %d-byte file (limit %d): window is not bounded",
			allocated, size, limit)
	}
}
