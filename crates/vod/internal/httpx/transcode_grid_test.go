// Transcode subtitle grid (B6, plan D3 and §7.7): a -q .vtt segment covers the
// fixed encoder grid the transcoded playlists name, not the remux grid.
package httpx

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"testing"

	"github.com/kownip/vod/internal/source"
)

const transcodeGridSRT = `1
00:00:01,000 --> 00:00:03,000
first

2
00:00:05,000 --> 00:00:11,000
second
`

// transcodeGridFixture writes a 12 s AVC + FLAC + SRT Matroska file whose video
// key frames sit on 0 s and 10 s, off the 4 s encoder grid. FLAC audio is not
// an MPEG-TS codec, so a remux of this file resolves to fMP4 and takes the
// key-frame-aligned grid — the grid a -q route must NOT use.
func transcodeGridFixture(t *testing.T) string {
	t.Helper()
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	dir := t.TempDir()
	srt := filepath.Join(dir, "subs.srt")
	if err := os.WriteFile(srt, []byte(transcodeGridSRT), 0o644); err != nil {
		t.Fatal(err)
	}
	out := filepath.Join(dir, "grid.mkv")
	cmd := exec.Command(ffmpeg, "-v", "error", "-y",
		"-f", "lavfi", "-i", "testsrc=size=320x180:rate=25:duration=12",
		"-f", "lavfi", "-i", "sine=frequency=440:duration=12",
		"-i", srt,
		"-map", "0:v", "-map", "1:a", "-map", "2:s",
		"-c:v", "libx264", "-preset", "ultrafast", "-g", "250", "-sc_threshold", "0",
		"-c:a", "flac", "-c:s", "srt", out)
	if b, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("ffmpeg could not build the fixture: %v: %s", err, b)
	}
	return out
}

func TestTranscodeSubtitleWindowUsesEncoderGrid(t *testing.T) {
	fixture := transcodeGridFixture(t)
	engine, err := NewEngine(source.DirSource{Root: filepath.Dir(fixture)}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = engine.Close() })
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	asset, err := engine.LoadAsset(ctx, filepath.Base(fixture))
	if err != nil {
		t.Fatal(err)
	}

	route, err := ParseRoute("/hls/grid.mkv/seg-1-t1-qh720r3000.vtt")
	if err != nil {
		t.Fatal(err)
	}
	if route.Transcode == nil {
		t.Fatal("route carries no transcode spec")
	}
	segMS := engine.SegmentConf().SegmentDuration
	total := transcodeGridMillis(asset)
	if total == 0 {
		t.Fatal("asset has no video timeline")
	}
	n := (total + segMS - 1) / segMS
	if n < 3 {
		t.Fatalf("video timeline is %d ms, want at least 3 segments of %d ms", total, segMS)
	}

	// Every segment the transcode playlist lists has the same window here.
	for k := uint32(0); k < uint32(n); k++ {
		start, end, ok := engine.embeddedSubtitleWindow(route, asset, k)
		wantStart, wantEnd, wantOK := TranscodeWindow(total, segMS, k)
		if !ok || !wantOK || start != wantStart || end != wantEnd {
			t.Errorf("segment %d window = [%d,%d) ok=%v, want [%d,%d) ok=%v",
				k, start, end, ok, wantStart, wantEnd, wantOK)
		}
	}
	// Past the encoder grid there is no window (the aligned remux grid of this
	// fixture is shorter, so this also rules out its use).
	if _, _, ok := engine.embeddedSubtitleWindow(route, asset, uint32(n)); ok {
		t.Errorf("segment %d is past the encoder grid but got a window", n)
	}

	// The same asset's remux window on the same index is on the aligned grid:
	// if it were identical, this regression check would prove nothing.
	remux, err := ParseRoute("/hls/grid.mkv/seg-1-t1.vtt")
	if err != nil {
		t.Fatal(err)
	}
	if remux.Transcode != nil {
		t.Fatal("the remux route carries a transcode spec")
	}
	encStart, encEnd, _ := TranscodeWindow(total, segMS, 1)
	remuxStart, remuxEnd, remuxOK := engine.embeddedSubtitleWindow(remux, asset, 1)
	if !remuxOK {
		t.Fatal("the remux route has no window for segment 2")
	}
	if remuxStart == encStart && remuxEnd == encEnd {
		t.Fatalf("remux window [%d,%d) equals the encoder grid; the grids do not differ",
			remuxStart, remuxEnd)
	}
}
