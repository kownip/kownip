// Backlog B2 (decode cost): what an index blob costs to encode, to decode, and
// to load from the store on a warm start. Everything runs on the corpus, so the
// numbers describe real Matroska frame tables rather than synthetic ones.
package httpx

import (
	"context"
	"os"
	"sort"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/source"
)

// benchMKVs returns the corpus directory and every MKV in it, sorted by name,
// so a real_world_1min.mkv fixture is measured the moment it is restored.
func benchMKVs(tb testing.TB) (string, []string) {
	tb.Helper()
	dir := corpusDir(tb)
	entries, err := os.ReadDir(dir)
	if err != nil {
		tb.Fatal(err)
	}
	var names []string
	for _, ent := range entries {
		if !ent.IsDir() && strings.HasSuffix(ent.Name(), ".mkv") {
			names = append(names, ent.Name())
		}
	}
	sort.Strings(names)
	if len(names) == 0 {
		tb.Skip("corpus has no MKV files")
	}
	return dir, names
}

// benchColdAsset parses one fixture through the serving path and returns its
// asset plus a release function. A fixture the cold parse cannot read (the
// known nocues deviation) skips its sub-benchmark instead of failing it.
func benchColdAsset(b *testing.B, dir, name string) (*Asset, func()) {
	b.Helper()
	e, err := NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		b.Fatal(err)
	}
	asset, release, err := e.loadAssetLease(context.Background(), name)
	if err != nil {
		_ = e.Close()
		b.Skipf("%s: cold parse failed: %v", name, err)
	}
	return asset, func() {
		release()
		_ = e.Close()
	}
}

// BenchmarkEncodeIndex measures serialising a cold-parsed MKV asset, and
// reports the blob it produces.
func BenchmarkEncodeIndex(b *testing.B) {
	dir, names := benchMKVs(b)
	for _, name := range names {
		b.Run(name, func(b *testing.B) {
			asset, release := benchColdAsset(b, dir, name)
			defer release()
			blob, err := EncodeIndex(asset)
			if err != nil {
				b.Fatalf("EncodeIndex: %v", err)
			}
			b.ReportAllocs()
			b.ResetTimer()
			for i := 0; i < b.N; i++ {
				if _, err := EncodeIndex(asset); err != nil {
					b.Fatalf("EncodeIndex: %v", err)
				}
			}
			// After ResetTimer, which clears extra metrics.
			b.ReportMetric(float64(len(blob)), "blob_bytes")
		})
	}
}

// BenchmarkDecodeIndex measures rebuilding the asset from its blob. SetBytes
// makes the MB/s column the compressed blob throughput.
func BenchmarkDecodeIndex(b *testing.B) {
	dir, names := benchMKVs(b)
	for _, name := range names {
		b.Run(name, func(b *testing.B) {
			asset, release := benchColdAsset(b, dir, name)
			defer release()
			blob, err := EncodeIndex(asset)
			if err != nil {
				b.Fatalf("EncodeIndex: %v", err)
			}
			if _, err := DecodeIndex(blob); err != nil {
				b.Fatalf("DecodeIndex: %v", err)
			}
			b.ReportAllocs()
			if n := len(blob); n > 0 {
				b.SetBytes(int64(n))
			}
			b.ResetTimer()
			for i := 0; i < b.N; i++ {
				if _, err := DecodeIndex(blob); err != nil {
					b.Fatalf("DecodeIndex: %v", err)
				}
			}
		})
	}
}

// BenchmarkWarmIndexLoad is the end-to-end warm start: a fresh engine's Probe
// (no memory entry, so the whole path runs) opens the file, reads the head and
// decodes the stored blob. This is what a second process pays per MKV.
func BenchmarkWarmIndexLoad(b *testing.B) {
	dir, names := benchMKVs(b)
	for _, name := range names {
		b.Run(name, func(b *testing.B) {
			st := &countingMemStore{}
			cold := indexEngine(b, dir, st)
			if _, _, err := cold.ProbeAsset(context.Background(), name); err != nil {
				b.Skipf("%s: cold parse failed: %v", name, err)
			}
			cold.FlushIndexWrites()
			if st.puts.Load() != 1 {
				b.Fatalf("cold probe wrote %d blobs, want 1", st.puts.Load())
			}

			warm := indexEngine(b, dir, st)
			b.ReportAllocs()
			b.ResetTimer()
			for i := 0; i < b.N; i++ {
				if _, _, err := warm.ProbeAsset(context.Background(), name); err != nil {
					b.Fatalf("warm probe: %v", err)
				}
			}
			b.StopTimer()
			if hits, _ := warm.IndexStats(); hits == 0 {
				b.Fatal("warm load never hit the store")
			}
		})
	}
}
