package hw

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/transcode/ffargs"
	"github.com/kownip/vod/internal/transcode/spec"
)

// TestRealToneMap is B8 HG10's positive path against a real ffmpeg that has the
// chain. It needs one: VOD_TONEMAP_FFMPEG names a binary with zscale (a
// jellyfin-ffmpeg; Homebrew's lacks libzimg), and VOD_TONEMAP_DIR a directory
// that binary can write to and the test can read (for a wrapper that runs it in
// a container, a mounted one). Without them the test skips.
func TestRealToneMap(t *testing.T) {
	ff, dir := os.Getenv("VOD_TONEMAP_FFMPEG"), os.Getenv("VOD_TONEMAP_DIR")
	if ff == "" || dir == "" {
		t.Skip("VOD_TONEMAP_FFMPEG and VOD_TONEMAP_DIR not set")
	}
	ctx := context.Background()
	c := Config{FFmpeg: ff, TempDir: dir}

	// The probe accepts the chain and sees a real conversion.
	st := ProbeToneMap(ctx, c, ffargs.ToneMapZscale, ffargs.Profile{})
	if !st.Usable {
		t.Fatalf("zscale chain: %+v", st)
	}
	t.Logf("zscale: luma %.1f against control %.1f", st.Luma, st.Naive)

	// A stream built by ffargs with the chain comes out SDR BT.709: an HDR input
	// (PQ, BT.2020, 10 bit) goes through the real argv.
	hdr := filepath.Join(dir, "vod-hdr-src.mp4")
	out := filepath.Join(dir, "vod-hdr-out")
	os.RemoveAll(out)
	if err := os.MkdirAll(out, 0o755); err != nil {
		t.Fatal(err)
	}
	defer os.Remove(hdr)
	defer os.RemoveAll(out)
	gen := exec.Command(ff, "-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=1280x720:r=25:d=6",
		"-vf", "format=yuv420p10le,setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc",
		"-c:v", "libx265", "-x265-params", "log-level=error", "-pix_fmt", "yuv420p10le", "-color_primaries", "bt2020",
		"-color_trc", "smpte2084", "-colorspace", "bt2020nc", hdr)
	if b, err := gen.CombinedOutput(); err != nil {
		t.Fatalf("generate HDR source: %v\n%s", err, b)
	}
	argv := ffargs.Build(ffargs.Job{
		FFmpeg: ff, InputURL: hdr, SegmentMS: 2000, VideoPos: 0, AudioPos: -1, BurnPos: -1,
		SrcWidth: 1280, SrcHeight: 720, Spec: spec.Spec{VideoCodec: "h264", MaxHeight: 720},
		Preset: "veryfast", ToneMap: ffargs.ToneMapZscale,
		OutputBase: "file://" + out,
	})
	// Write to files instead of PUT to a server, and read the file without the
	// network-only input options.
	var args []string
	for i := 0; i < len(argv); i++ {
		switch argv[i] {
		case "-reconnect", "-reconnect_on_network_error", "-reconnect_delay_max", "-method", "-http_persistent":
			i++
		case "-hls_segment_filename":
			args = append(args, argv[i], filepath.Join(out, "seg-%d.ts"))
			i++
		default:
			args = append(args, argv[i])
		}
	}
	argv = args
	argv[len(argv)-1] = filepath.Join(out, "ffmpeg.m3u8")
	if b, err := exec.Command(argv[0], argv[1:]...).CombinedOutput(); err != nil {
		t.Fatalf("run: %v\n%s\nargv: %s", err, b, strings.Join(argv, " "))
	}
	seg := filepath.Join(out, "seg-0.ts")
	b, err := exec.Command(ff, "-hide_banner", "-i", seg, "-f", "null", "-").CombinedOutput()
	if err != nil {
		t.Fatalf("decode %s: %v\n%s", seg, err, b)
	}
	log := string(b)
	for _, want := range []string{"bt709", "yuv420p"} {
		if !strings.Contains(log, want) {
			t.Errorf("output stream lacks %q:\n%s", want, log)
		}
	}
	if strings.Contains(log, "smpte2084") || strings.Contains(log, "bt2020") {
		t.Errorf("output is still tagged HDR:\n%s", log)
	}
}
