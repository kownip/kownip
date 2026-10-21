// C1 stage 2 (MKV): bytes read from disk per request class, mirroring
// c1_reads_test.go (stage 1, MP4). The MKV load path reads the 64 KiB head,
// the metadata sections, and the full-range Cues-selected frame window —
// then retains only the frame tables (absolute offsets) plus the ID, never
// media. A segment request reads one span covering its selected samples;
// a warm segment adds no metadata bytes.
//
// What this does NOT pin (deliberately): metadata-only manifests and
// per-request small windows. Both change output bytes (D8's frame-extent
// rule needs TotalFramesDuration, the master BANDWIDTH needs
// TotalFramesSize, and a windowed tail parse tiles different durations —
// internal/mkv TestC1TailWindow* pins both cases), so the window stays
// full-range and the manifest parses the full table. The win is retained
// bytes (tables, not media), not read bytes.
package httpx

import (
	"context"
	"os"
	"path/filepath"
	"reflect"
	"testing"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/source"
)

func c1MKVEngine(t *testing.T, root string) (*Engine, string, string) {
	t.Helper()
	engine, err := NewEngine(source.DirSource{Root: root}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	mapped := filepath.Join(root, "avc_aac.mkv")
	st, err := os.Stat(mapped)
	if err != nil {
		t.Fatal(err)
	}
	t.Logf("fixture avc_aac.mkv: %d bytes", st.Size())
	return engine, mapped, root
}

// TestC1MKVAssetMatchesWholeFileParse proves the read-path migration changed
// no table: the ReadAt-loaded asset's tracks are DeepEqual to the legacy
// whole-file parse of the same bytes (both record absolute offsets since
// stage 2), while retaining no media.
func TestC1MKVAssetMatchesWholeFileParse(t *testing.T) {
	corpus, err := filepath.Abs("../../tests/corpus/files")
	if err != nil {
		t.Fatal(err)
	}
	engine, mapped, _ := c1MKVEngine(t, corpus)
	asset, err := engine.LoadAsset(context.Background(), filepath.Base(mapped))
	if err != nil {
		t.Fatalf("LoadAsset: %v", err)
	}
	if len(asset.Data) != 0 {
		t.Fatalf("MKV asset retains %d data bytes, want 0", len(asset.Data))
	}
	if len(asset.FrameWindow) != 0 {
		t.Fatalf("MKV asset retains %d window bytes, want 0 (retired)", len(asset.FrameWindow))
	}
	if asset.ID == "" {
		t.Fatal("MKV asset has no ID for span reads")
	}
	data, err := os.ReadFile(mapped)
	if err != nil {
		t.Fatal(err)
	}
	legacy, err := engine.parseAsset(data)
	if err != nil {
		t.Fatalf("parseAsset: %v", err)
	}
	if !reflect.DeepEqual(asset.Tracks, legacy.Tracks) {
		t.Fatal("ReadAt-loaded tracks differ from the whole-file parse")
	}
	if asset.DurationMillis != legacy.DurationMillis {
		t.Fatalf("duration %d, legacy %d", asset.DurationMillis, legacy.DurationMillis)
	}
	if n := len(asset.Tracks[0].Frames) + len(asset.Tracks[1].Frames); n != 360+564 {
		t.Fatalf("frames = %d, want 924", n)
	}
}

// TestC1MKVManifestReadsNoSamples pins the cold-load accounting: metadata
// sections plus the full-range window cross the wire (the manifest parses
// the full table), sample bytes never do, and a warm load reads nothing.
func TestC1MKVManifestReadsNoSamples(t *testing.T) {
	corpus, err := filepath.Abs("../../tests/corpus/files")
	if err != nil {
		t.Fatal(err)
	}
	engine, mapped, _ := c1MKVEngine(t, corpus)
	st, _ := os.Stat(mapped)
	engine.ResetReadCounters()
	asset, err := engine.LoadAsset(context.Background(), filepath.Base(mapped))
	if err != nil {
		t.Fatal(err)
	}
	meta, sample := engine.ReadBytes()
	t.Logf("mkv cold load: metadata=%d sample=%d file=%d", meta, sample, st.Size())
	if sample != 0 {
		t.Fatalf("cold load read %d sample bytes, want 0", sample)
	}
	if meta == 0 {
		t.Fatal("cold load read no metadata bytes")
	}
	// Warm: the cached asset serves manifests with no further reads.
	engine.ResetReadCounters()
	asset2, err := engine.LoadAsset(context.Background(), filepath.Base(mapped))
	if err != nil {
		t.Fatal(err)
	}
	if asset2 != asset {
		t.Fatal("second load missed the metadata cache")
	}
	route, err := ParseRoute("/local/hls/content/avc_aac.mkv/index-v1-a1.m3u8")
	if err != nil {
		t.Fatal(err)
	}
	tracks, err := engine.ServeTracks(route, asset2)
	if err != nil {
		t.Fatal(err)
	}
	durs, err := engine.ManifestDurationsForTracks(tracks)
	if err != nil {
		t.Fatal(err)
	}
	_ = durs
	meta2, sample2 := engine.ReadBytes()
	t.Logf("mkv warm manifest: metadata=%d sample=%d", meta2, sample2)
	if meta2 != 0 || sample2 != 0 {
		t.Fatalf("warm manifest read metadata=%d sample=%d, want 0/0", meta2, sample2)
	}
}

// TestC1MKVSegmentReadsSpanWarm covers both mux paths (TS and fMP4): the
// cold segment pays metadata plus its sample span, the warm one only its
// span, and both spans stay far below the file size.
func TestC1MKVSegmentReadsSpanWarm(t *testing.T) {
	corpus, err := filepath.Abs("../../tests/corpus/files")
	if err != nil {
		t.Fatal(err)
	}
	_, mapped, _ := c1MKVEngine(t, corpus)
	st, _ := os.Stat(mapped)
	for _, uri := range []string{
		"/local/hls/content/avc_aac.mkv/seg-1-v1-a1.ts",
		"/local/hlsfmp4/content/avc_aac.mkv/seg-1-v1-a1.m4s",
	} {
		fresh, err := NewEngine(source.DirSource{Root: corpus}, 4000)
		if err != nil {
			t.Fatal(err)
		}
		route, err := ParseRoute(uri)
		if err != nil {
			t.Fatal(err)
		}
		asset, err := fresh.LoadAsset(context.Background(), filepath.Base(mapped))
		if err != nil {
			t.Fatal(err)
		}
		var body []byte
		if len(uri) > 4 && uri[len(uri)-3:] == ".ts" {
			body, _, err = fresh.TSBody(route, asset)
		} else {
			body, _, err = fresh.FragmentBody(route, asset)
		}
		if err != nil {
			t.Fatalf("%s: %v", uri, err)
		}
		meta1, sample1 := fresh.ReadBytes()
		t.Logf("%s cold: metadata=%d sample=%d body=%d file=%d", uri, meta1, sample1, len(body), st.Size())
		if sample1 == 0 {
			t.Fatalf("%s: cold segment read no sample bytes", uri)
		}
		if sample1 >= uint64(st.Size()) {
			t.Fatalf("%s: cold span %d exceeds file %d", uri, sample1, st.Size())
		}
		// Warm: a later segment adds sample bytes only.
		var uri2 string
		if uri[len(uri)-3:] == ".ts" {
			uri2 = "/local/hls/content/avc_aac.mkv/seg-2-v1-a1.ts"
		} else {
			uri2 = "/local/hlsfmp4/content/avc_aac.mkv/seg-2-v1-a1.m4s"
		}
		route2, err := ParseRoute(uri2)
		if err != nil {
			t.Fatal(err)
		}
		fresh.ResetReadCounters()
		asset2, err := fresh.LoadAsset(context.Background(), filepath.Base(mapped))
		if err != nil {
			t.Fatal(err)
		}
		if asset2 != asset {
			t.Fatal("second load missed the metadata cache")
		}
		if uri[len(uri)-3:] == ".ts" {
			_, _, err = fresh.TSBody(route2, asset2)
		} else {
			_, _, err = fresh.FragmentBody(route2, asset2)
		}
		if err != nil {
			t.Fatalf("%s: %v", uri2, err)
		}
		meta2, sample2 := fresh.ReadBytes()
		t.Logf("%s warm: metadata=%d sample=%d file=%d", uri2, meta2, sample2, st.Size())
		if meta2 != 0 {
			t.Fatalf("%s: warm segment re-read %d metadata bytes, want 0", uri2, meta2)
		}
		if sample2 == 0 || sample2 >= uint64(st.Size()) {
			t.Fatalf("%s: warm span = %d, want (0, file)", uri2, sample2)
		}
	}
}

// TestC1MKVRealFixtureColdLoad logs the cold-load accounting on the 277 MB
// real fixture: sections are KiBs, the full-range window is ~the file, and
// no sample byte crosses the wire. The parse takes seconds; check-real
// covers the file end to end.
func TestC1MKVRealFixtureColdLoad(t *testing.T) {
	realDir, err := filepath.Abs("../../tests/corpus/real")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(realDir, "real_world_1min.mkv")); err != nil {
		t.Skipf("real corpus absent: %v", err)
	}
	engine, err := NewEngine(source.DirSource{Root: realDir}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	mapped := filepath.Join(realDir, "real_world_1min.mkv")
	st, _ := os.Stat(mapped)
	engine.ResetReadCounters()
	asset, err := engine.LoadAsset(context.Background(), filepath.Base(mapped))
	if err != nil {
		t.Fatal(err)
	}
	meta, sample := engine.ReadBytes()
	n := 0
	for i := range asset.Tracks {
		n += len(asset.Tracks[i].Frames)
	}
	t.Logf("real cold load: metadata=%d sample=%d file=%d frames=%d tracks=%d",
		meta, sample, st.Size(), n, len(asset.Tracks))
	if sample != 0 {
		t.Fatalf("cold load read %d sample bytes, want 0", sample)
	}
	if len(asset.Data) != 0 || len(asset.FrameWindow) != 0 {
		t.Fatalf("real asset retains data=%d window=%d, want 0/0", len(asset.Data), len(asset.FrameWindow))
	}
	if n != 1443+704+704 {
		t.Fatalf("frames = %d, want 2851", n)
	}
}

// TestC1ReadAtFlags pins the flag handling in the ReadAt loop (C1 stage 2,
// item 4): allow-empty turns an EOF read into an empty success, a plain EOF
// read is a 404-class miss, and realloc is accepted (one-shot allocation has
// nothing to grow).
func TestC1ReadAtFlags(t *testing.T) {
	dir := t.TempDir()
	engine, err := NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	f, err := os.Create(filepath.Join(dir, "x.bin"))
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	if _, err := f.Write(make([]byte, 100)); err != nil {
		t.Fatal(err)
	}
	if _, err := engine.readAt(f, 50, 50, false, 0); err != nil {
		t.Fatalf("in-file read: %v", err)
	}
	if _, err := engine.readAt(f, 200, 10, false, 0); err == nil {
		t.Fatal("past-EOF read without allow-empty succeeded, want miss")
	}
	buf, err := engine.readAt(f, 200, 10, false, media.ReadFlagAllowEmptyRead)
	if err != nil || len(buf) != 0 {
		t.Fatalf("past-EOF allow-empty = %d bytes %v, want 0 nil", len(buf), err)
	}
	buf, err = engine.readAt(f, 90, 50, false, media.ReadFlagAllowEmptyRead)
	if err != nil || len(buf) != 10 {
		t.Fatalf("short allow-empty = %d bytes %v, want 10 nil", len(buf), err)
	}
	if _, err := engine.readAt(f, 0, 10, false, media.ReadFlagReallocBuffer); err != nil {
		t.Fatalf("realloc read: %v", err)
	}
	if _, err := engine.readAt(f, 0, 0, false, media.ReadFlagAllowEmptyRead); err != nil {
		t.Fatalf("empty allow-empty: %v", err)
	}
}
