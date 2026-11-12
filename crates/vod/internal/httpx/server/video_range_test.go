// The HLS master advertises the source's real HDR signalling as VIDEO-RANGE:
// without it Safari will not treat an HDR10 stream as HDR.
package server

import (
	"net/http"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

func TestHLSMasterVideoRangeFromSource(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	dir := t.TempDir()
	for _, tc := range []struct {
		name, trc string
	}{
		{"pq.mkv", "smpte2084"},
		{"hlg.mkv", "arib-std-b67"},
		{"pq.mp4", "smpte2084"},
		{"sdr.mkv", "bt709"},
	} {
		out, err := exec.Command(ffmpeg, "-v", "error", "-y",
			"-f", "lavfi", "-i", "testsrc2=size=160x120:rate=10:duration=1",
			"-vf", "setparams=color_primaries=bt2020:color_trc="+tc.trc+":colorspace=bt2020nc",
			"-c:v", "libx264", "-pix_fmt", "yuv420p10le", "-profile:v", "high10",
			"-color_primaries", "bt2020", "-colorspace", "bt2020nc", "-color_trc", tc.trc,
			filepath.Join(dir, tc.name)).CombinedOutput()
		if err != nil {
			t.Skipf("ffmpeg could not build %s: %v: %s", tc.name, err, out)
		}
	}
	h := testServer(t, dir)
	for _, tc := range []struct{ name, want string }{
		{"pq.mkv", "VIDEO-RANGE=PQ"},
		// Deliberate divergence from the reference, which labels HLG as PQ.
		{"hlg.mkv", "VIDEO-RANGE=HLG"},
		{"pq.mp4", "VIDEO-RANGE=PQ"},
		{"sdr.mkv", "VIDEO-RANGE=SDR"},
	} {
		status, body := fetch(t, h, "/hls/"+tc.name+"/master.m3u8")
		if status != http.StatusOK {
			t.Fatalf("%s master -> %d: %s", tc.name, status, body)
		}
		if !strings.Contains(string(body), tc.want) {
			t.Errorf("%s master lacks %s:\n%s", tc.name, tc.want, body)
		}
	}
}
