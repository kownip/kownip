package vod_test

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kownip/vod"
)

// HG11 (backlog B8 P7): the HEVC rendition is offered only when a hardware
// encoder passed the probe for it, is fMP4 only, carries the hvc1 tag, and
// passes TG3 (cold seeks on the grid, first frame close to the source, splice).
// It needs a hardware backend (VOD_HW) and skips without one, because HEVC has
// no software encoder.
func TestTranscodeHG11HEVC(t *testing.T) {
	if os.Getenv("VOD_HW") == "" {
		t.Skip("HEVC output needs a hardware encoder: set VOD_HW (make check-transcode-hw)")
	}
	ffmpeg, ffprobe := tcFFmpeg(t), tcFFprobe(t)
	token := fmt.Sprintf("qx%dr0", tcAVMaxHeight)
	src := filepath.Join(tcCorpus(t), tcAVFixture)
	storage := vod.StorageMemory

	grid := tcNewRig(t, storage, tcAVGridMS, nil)
	offered := false
	for _, c := range grid.engine.Capabilities().Transcode.VideoCodecs {
		offered = offered || c == "hevc"
	}
	if !offered {
		t.Fatalf("hevc is not in Capabilities.Transcode.VideoCodecs: %v",
			grid.engine.Capabilities().Transcode.VideoCodecs)
	}
	// HEVC in MPEG-TS is not offered.
	if code, _ := grid.fetch(tcSegURL(tcAVFixture, 0, token)); code != 404 {
		t.Errorf("hevc over MPEG-TS: status %d, want 404", code)
	}
	pl := fmFetchPlaylist(t, grid, tcAVFixture, token)
	n := len(pl.segments)
	if n < 5 {
		t.Fatalf("grid N = %d, want at least 5", n)
	}
	master := string(grid.mustFetch(t, fmt.Sprintf("/hlsfmp4/%s/master-v1-a1-%s.m3u8", tcAVFixture, token)))
	if !strings.Contains(master, "hvc1.1.6.L123.B0") {
		t.Errorf("master lacks the hvc1 CODECS value:\n%s", master)
	}
	grid.Close(t)

	for _, k := range []int{0, 3, n - 1} {
		k := k
		t.Run(fmt.Sprintf("K=%d", k), func(t *testing.T) {
			rig := tcNewRig(t, storage, tcAVGridMS, nil)
			init := rig.mustFetch(t, fmInitPath(t, pl, tcAVFixture))
			seg := rig.mustFetch(t, fmSegPath(t, pl, tcAVFixture, k))
			if k == 0 {
				out := string(tcRun(t, ffprobe, "-v", "error", "-select_streams", "v:0",
					"-show_entries", "stream=codec_name,codec_tag_string", "-of", "csv=p=0",
					fmConcat(t, "hevc.mp4", init, seg)))
				if !strings.Contains(out, "hevc") || !strings.Contains(out, "hvc1") {
					t.Errorf("video stream = %q, want hevc with the hvc1 tag", strings.TrimSpace(out))
				}
			}
			want := float64(tcBaseOffsetMS)/1000 + float64(k*tcAVGridMS)/1000
			fmCheckTimestamps(t, init, seg, want, 0.001, 0.050)
			fmCheckFirstFrame(t, ffmpeg, src, tcSecs(k*tcAVGridMS), tcAVWidth, tcAVHeight, tcAVMaxHeight, init, seg)
		})
	}
	for _, k := range []int{0, 3} {
		k := k
		t.Run(fmt.Sprintf("splice K=%d", k), func(t *testing.T) {
			fmCheckSplice(t, storage, tcAVGridMS, "", tcAVFixture, token, pl, k, 0.001, 0.050)
		})
	}
}
