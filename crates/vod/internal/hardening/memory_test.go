package hardening

import (
	"os"
	"path/filepath"
	"runtime"
	"testing"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/mkv"
	"github.com/kownip/vod/internal/mp4"
)

// TestParseMemoryCeiling pins the peak allocation of a full parse relative
// to the input size, via runtime.ReadMemStats TotalAlloc deltas (cumulative,
// so GC cannot hide retained garbage). The largest fixtures stand in for the
// corpus: avc_aac_allkey.mp4 (4.86MB, every frame a key) and avc_aac.mkv
// (3.20MB).
//
// The ceiling is justified from the measurement, not guessed: see the log
// lines and the ratio math in the failure message. Rationale for headroom:
// frame tables are ~20 B/frame plus per-track slices (KBs for the corpus),
// the MP4 moov is referenced by views (retained with the input, which the
// caller owns), and the MKV section payloads are the only full copies — so
// anything above a small multiple of the input size means a table blew up
// (e.g. a validator stopped bounding a preallocation).
func TestParseMemoryCeiling(t *testing.T) {
	mp4Data, err := os.ReadFile(filepath.Join("..", "..", "tests", "corpus", "files", "avc_aac_allkey.mp4"))
	if err != nil {
		t.Fatalf("corpus: %v", err)
	}
	mkvData, err := os.ReadFile(filepath.Join("..", "..", "tests", "corpus", "files", "avc_aac.mkv"))
	if err != nil {
		t.Fatalf("corpus: %v", err)
	}

	measure := func(parse func()) uint64 {
		runtime.GC()
		var before, after runtime.MemStats
		runtime.ReadMemStats(&before)
		parse()
		runtime.ReadMemStats(&after)
		return after.TotalAlloc - before.TotalAlloc
	}

	var mp4Frames, mkvFrames uint64
	mp4Peak := measure(func() {
		tracks, err := mp4.ParseFile(mp4Data, mp4.ParseOptions{})
		if err != nil {
			t.Fatalf("mp4 parse: %v", err)
		}
		for _, tr := range tracks.Tracks {
			mp4Frames += uint64(tr.FrameCount)
		}
		runtime.KeepAlive(tracks)
	})
	mkvPeak := measure(func() {
		tracks, md, err := mkv.ParseAll(mkvData, media.ParseParams{CodecsMask: ^uint64(0)})
		if err != nil {
			t.Fatalf("mkv parse: %v", err)
		}
		for _, tr := range tracks {
			mkvFrames += uint64(tr.FrameCount)
		}
		runtime.KeepAlive(md)
	})
	runtime.KeepAlive(mp4Data)
	runtime.KeepAlive(mkvData)

	mp4Ratio := float64(mp4Peak) / float64(len(mp4Data))
	mkvRatio := float64(mkvPeak) / float64(len(mkvData))
	t.Logf("mp4 allkey: input %d B, peak alloc %d B (%.2fx), %d frames",
		len(mp4Data), mp4Peak, mp4Ratio, mp4Frames)
	t.Logf("mkv avc_aac: input %d B, peak alloc %d B (%.2fx), %d frames",
		len(mkvData), mkvPeak, mkvRatio, mkvFrames)

	// Pinned ceiling: 6x the input size. Measured 0.01-0.03x (tables are
	// ~20 B/frame; the corpus tops out near 1k frames). 6x is calibrated so
	// a table scaled by DECLARED counts still fires it: 1M frames (the
	// reference's default max_frame_count) at 20 B/frame is ~20MB, above
	// 6x the largest fixture (6 x 3.2MB = 19MB). A validator regression
	// that preallocates by declared rather than present counts trips this
	// test; legitimate growth (larger fixtures, more frames) stays linear
	// in present bytes and far below it.
	const ceiling = 6.0
	if mp4Ratio > ceiling {
		t.Fatalf("mp4 peak %.2fx input, ceiling %.1fx", mp4Ratio, ceiling)
	}
	if mkvRatio > ceiling {
		t.Fatalf("mkv peak %.2fx input, ceiling %.1fx", mkvRatio, ceiling)
	}
}
