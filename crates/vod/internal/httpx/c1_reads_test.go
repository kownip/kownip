// C1 stage-1 proof: bytes read from disk per request class on a moov-at-end
// MP4. avc_aac.mp4 is 3,206,152 B with moov at 3,194,382 (11,770 B), so a
// metadata-only manifest must read ~77 KB (64 KiB head + moov tail) and a
// segment its span plus that metadata once — the second segment must add no
// metadata bytes (cache hit). Manifests keep the full frame table (frames
// come from moov), so the segmenter and D8 frame-extent logic are untouched;
// only media bytes stay on disk.
package httpx

import (
	"context"
	"os"
	"path/filepath"
	"testing"

	"github.com/kownip/vod/internal/source"
)

func c1Engine(t *testing.T) (*Engine, string) {
	t.Helper()
	corpus, err := filepath.Abs("../../tests/corpus/files")
	if err != nil {
		t.Fatal(err)
	}
	engine, err := NewEngine(source.DirSource{Root: corpus}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	mapped := filepath.Join(corpus, "avc_aac.mp4")
	st, err := os.Stat(mapped)
	if err != nil {
		t.Fatal(err)
	}
	t.Logf("fixture avc_aac.mp4: %d bytes", st.Size())
	return engine, mapped
}

func TestC1ManifestReadsMetadataOnly(t *testing.T) {
	engine, mapped := c1Engine(t)
	for _, uri := range []string{
		"/local/hls/content/avc_aac.mp4/index-v1-a1.m3u8",
		"/local/dash/content/avc_aac.mp4/manifest-v1.mpd",
	} {
		engine.ResetReadCounters()
		// Fresh engine per URI so each manifest pays its own cold metadata.
		fresh, err := NewEngine(source.DirSource{Root: filepath.Dir(mapped)}, 4000)
		if err != nil {
			t.Fatal(err)
		}
		route, err := ParseRoute(uri)
		if err != nil {
			t.Fatalf("%s: %v", uri, err)
		}
		asset, err := fresh.LoadAsset(context.Background(), filepath.Base(mapped))
		if err != nil {
			t.Fatalf("%s: %v", uri, err)
		}
		if len(asset.Data) != 0 {
			t.Fatalf("%s: MP4 asset retains %d data bytes, want 0", uri, len(asset.Data))
		}
		tracks, err := fresh.ServeTracks(route, asset)
		if err != nil {
			t.Fatalf("%s: %v", uri, err)
		}
		durs, err := fresh.ManifestDurationsForTracks(tracks)
		if err != nil {
			t.Fatalf("%s: %v", uri, err)
		}
		_ = durs
		meta, sample := fresh.ReadBytes()
		st, _ := os.Stat(mapped)
		t.Logf("%s: metadata=%d sample=%d file=%d", uri, meta, sample, st.Size())
		if sample != 0 {
			t.Fatalf("%s: manifest read %d sample bytes, want 0", uri, sample)
		}
		if meta >= uint64(st.Size()) {
			t.Fatalf("%s: manifest read %d metadata bytes, want far below file size %d", uri, meta, st.Size())
		}
	}
}

func TestC1SegmentReadsSpanPlusMetadataOnce(t *testing.T) {
	engine, mapped := c1Engine(t)
	st, _ := os.Stat(mapped)

	route, err := ParseRoute("/local/hlsfmp4/content/avc_aac.mp4/seg-1-v1-a1.m4s")
	if err != nil {
		t.Fatal(err)
	}
	engine.ResetReadCounters()
	asset, err := engine.LoadAsset(context.Background(), filepath.Base(mapped))
	if err != nil {
		t.Fatal(err)
	}
	body, _, err := engine.FragmentBody(route, asset)
	if err != nil {
		t.Fatal(err)
	}
	meta1, sample1 := engine.ReadBytes()
	t.Logf("seg-1 (cold): metadata=%d sample=%d body=%d file=%d", meta1, sample1, len(body), st.Size())
	if meta1+sample1 >= uint64(st.Size()) {
		t.Fatalf("cold segment read %d bytes, want below file size %d", meta1+sample1, st.Size())
	}
	if sample1 == 0 {
		t.Fatal("cold segment read no sample bytes")
	}

	// Second segment: metadata must come from the cache (no re-read).
	route2, err := ParseRoute("/local/hlsfmp4/content/avc_aac.mp4/seg-2-v1-a1.m4s")
	if err != nil {
		t.Fatal(err)
	}
	engine.ResetReadCounters()
	asset2, err := engine.LoadAsset(context.Background(), filepath.Base(mapped))
	if err != nil {
		t.Fatal(err)
	}
	if asset2 != asset {
		t.Fatal("second load missed the metadata cache")
	}
	body2, _, err := engine.FragmentBody(route2, asset2)
	if err != nil {
		t.Fatal(err)
	}
	meta2, sample2 := engine.ReadBytes()
	t.Logf("seg-2 (warm): metadata=%d sample=%d body=%d file=%d", meta2, sample2, len(body2), st.Size())
	if meta2 != 0 {
		t.Fatalf("warm segment re-read %d metadata bytes, want 0 (cache hit)", meta2)
	}
	if meta2+sample2 >= uint64(st.Size()) {
		t.Fatalf("warm segment read %d bytes, want below file size %d", meta2+sample2, st.Size())
	}
}

func TestC1FaststartReadsHeadOnly(t *testing.T) {
	corpus, err := filepath.Abs("../../tests/corpus/files")
	if err != nil {
		t.Fatal(err)
	}
	engine, err := NewEngine(source.DirSource{Root: corpus}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	mapped := filepath.Join(corpus, "avc_aac_faststart.mp4")
	engine.ResetReadCounters()
	if _, err := engine.LoadAsset(context.Background(), filepath.Base(mapped)); err != nil {
		t.Fatal(err)
	}
	meta, sample := engine.ReadBytes()
	st, _ := os.Stat(mapped)
	t.Logf("faststart cold load: metadata=%d sample=%d file=%d", meta, sample, st.Size())
	if sample != 0 {
		t.Fatalf("faststart load read %d sample bytes, want 0", sample)
	}
	if meta > mp4HeadSize {
		t.Fatalf("faststart load read %d metadata bytes, want at most the %d head", meta, mp4HeadSize)
	}
}
