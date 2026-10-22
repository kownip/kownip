package vod

import (
	"context"
	"os/exec"
	"path/filepath"
	"testing"
)

// TestProbeMKVHDRFromRealMuxer pins the Matroska element ids against a file a
// real muxer wrote (ffmpeg): Colour (0x55B0) holds TransferCharacteristics at
// 0x55BA; 0x55B9 is Range. A test that builds its fixture from the code's own
// constant cannot catch a wrong id, so this one must use ffmpeg (skipped when
// ffmpeg is missing).
func TestProbeMKVHDRFromRealMuxer(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	dir := t.TempDir()
	for _, c := range []struct{ name, trc, want string }{
		{"hdr10.mkv", "smpte2084", "hdr10"},
		{"hlg.mkv", "arib-std-b67", "hlg"},
		{"sdr.mkv", "bt709", ""},
	} {
		out, err := exec.Command(ffmpeg, "-v", "error", "-y",
			"-f", "lavfi", "-i", "testsrc2=size=160x120:rate=10:duration=1",
			"-vf", "setparams=color_primaries=bt2020:color_trc="+c.trc+":colorspace=bt2020nc",
			"-c:v", "libx264", "-pix_fmt", "yuv420p10le", "-profile:v", "high10",
			"-color_primaries", "bt2020", "-colorspace", "bt2020nc", "-color_trc", c.trc,
			filepath.Join(dir, c.name)).CombinedOutput()
		if err != nil {
			t.Skipf("ffmpeg could not build %s: %v: %s", c.name, err, out)
		}
	}
	e, err := New(Options{Root: dir})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = e.Close() })
	for _, c := range []struct{ name, want string }{
		{"hdr10.mkv", "hdr10"}, {"hlg.mkv", "hlg"}, {"sdr.mkv", ""},
	} {
		info, err := e.Probe(context.Background(), c.name)
		if err != nil {
			t.Fatalf("%s: %v", c.name, err)
		}
		var got string
		for _, tr := range info.Tracks {
			if tr.Video != nil {
				got = tr.Video.HDR
			}
		}
		if got != c.want {
			t.Errorf("%s: HDR = %q, want %q", c.name, got, c.want)
		}
	}
}
