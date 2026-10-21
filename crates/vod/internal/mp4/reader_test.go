package mp4

import (
	"os"
	"path/filepath"
	"testing"

	"github.com/kownip/vod/internal/testutil"
)

// Fixtures with per-track ffprobe goldens (internal/mp4/testdata/frames).
// Track order follows the demuxer: video first, then audio in file order.
var goldenFixtures = []string{
	"avc_aac.mp4",
	"avc_aac_2audio.mp4",
	"avc_aac_allkey.mp4",
	"avc_aac_faststart.mp4",
	"avc_aac_negcts.mp4",
	"avc_aac_vfr.mp4",
	"avc_ac3.mp4",
	"hevc_aac.mp4",
	"tiny_3s.mp4",
	"vp9_opus.mp4",
}

func corpusPath(t *testing.T, fixture string) string {
	t.Helper()
	path := filepath.Join("..", "..", "tests", "corpus", "files", fixture)
	if _, err := os.Stat(path); err != nil {
		t.Skipf("corpus file %s not present: %v", path, err)
	}
	return path
}

func parseFixture(t *testing.T, fixture string) []byte {
	t.Helper()
	data, err := os.ReadFile(corpusPath(t, fixture))
	if err != nil {
		t.Fatalf("read %s: %v", fixture, err)
	}
	return data
}

func TestGoldenFixtures(t *testing.T) {
	for _, fixture := range goldenFixtures {
		t.Run(fixture, func(t *testing.T) {
			data := parseFixture(t, fixture)
			golden := testutil.LoadGolden(t, filepath.Join("testdata", "frames", fixture+".json"))
			tracks, err := ParseFile(data, ParseOptions{})
			if err != nil {
				t.Fatalf("ParseFile: %v", err)
			}
			if uint32(len(tracks.Tracks)) != uint32(len(golden.Tracks)) {
				t.Fatalf("track count %d, want %d", len(tracks.Tracks), len(golden.Tracks))
			}
			for i := range golden.Tracks {
				got := tracks.Tracks[i]
				want := &golden.Tracks[i]
				testutil.CompareTrack(t, fixture+" track", got.Frames, want, testutil.CompareOptions{})
				if want.MediaType == "video" {
					testutil.CompareVideoInitialPTSDelay(t, fixture, got.MediaInfo.Video, want)
				}
			}
		})
	}
}

// NOTE: the capture artifact that used to live in the hevc golden (frame 0
// carrying pts_delay 0 instead of 1024, because the capture script used
// `p.get("pts") or dts` and ffprobe reports pts=0 for that frame) has been
// fixed at the source: tests/tools/capture_frame_goldens.py now distinguishes
// None from 0, and the golden was regenerated. Verified blast radius: exactly
// that one field in that one file changed. The golden is therefore compared
// directly, with no shim.
