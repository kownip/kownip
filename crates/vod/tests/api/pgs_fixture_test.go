package vod_test

// Checks for the PGS fixture avc_aac_pgs.mkv (tests/corpus/pgsgen writes the
// .sup, make_corpus.sh muxes it). ffprobe and ffmpeg are the oracles: the
// fixture must look like a real PGS track to them before Probe is tested
// against it.

import (
	"bytes"
	"context"
	"encoding/json"
	"os/exec"
	"path/filepath"
	"testing"

	"github.com/kownip/vod"
)

const pgsFixture = "avc_aac_pgs.mkv"

// pgsRun runs a tool and returns its stdout, failing the test with stderr
// when it exits non-zero.
func pgsRun(t *testing.T, tool string, args ...string) []byte {
	t.Helper()
	cmd := exec.Command(tool, args...)
	var stderr bytes.Buffer
	cmd.Stderr = &stderr
	out, err := cmd.Output()
	if err != nil {
		t.Fatalf("%s %v: %v: %s", tool, args, err, stderr.String())
	}
	return out
}

// pgsFixturePath returns the corpus path of the fixture. A missing file is a
// failure, not a skip: the corpus is built by `make corpus` before the tests.
func pgsFixturePath(t *testing.T) string {
	t.Helper()
	path, err := filepath.Abs(filepath.Join("..", "corpus", "files", pgsFixture))
	if err != nil {
		t.Fatal(err)
	}
	return path
}

// TestPGSFixtureStreams checks the container as ffprobe sees it: one PGS
// subtitle stream and six packets, one per display set (three shows and three
// clears).
func TestPGSFixtureStreams(t *testing.T) {
	if _, err := exec.LookPath("ffmpeg"); err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	path := pgsFixturePath(t)

	var streams struct {
		Streams []struct {
			CodecName string `json:"codec_name"`
		} `json:"streams"`
	}
	out := pgsRun(t, "ffprobe", "-v", "error", "-select_streams", "s",
		"-show_entries", "stream=codec_name", "-of", "json", path)
	if err := json.Unmarshal(out, &streams); err != nil {
		t.Fatalf("ffprobe streams JSON: %v: %s", err, out)
	}
	if len(streams.Streams) != 1 || streams.Streams[0].CodecName != "hdmv_pgs_subtitle" {
		t.Fatalf("subtitle streams = %+v, want one hdmv_pgs_subtitle", streams.Streams)
	}

	var packets struct {
		Packets []struct {
			PTSTime string `json:"pts_time"`
		} `json:"packets"`
	}
	out = pgsRun(t, "ffprobe", "-v", "error", "-select_streams", "s",
		"-show_entries", "packet=pts_time", "-of", "json", path)
	if err := json.Unmarshal(out, &packets); err != nil {
		t.Fatalf("ffprobe packets JSON: %v: %s", err, out)
	}
	if len(packets.Packets) != 6 {
		t.Fatalf("subtitle packets = %d, want 6 (3 shows, 3 clears)", len(packets.Packets))
	}
}

// TestPGSFixtureProbe checks that vod's Probe lists the track as PGS.
func TestPGSFixtureProbe(t *testing.T) {
	dir := filepath.Dir(pgsFixturePath(t))
	e, err := vod.New(vod.Options{Root: dir})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	t.Cleanup(func() { _ = e.Close() })

	info, err := e.Probe(context.Background(), pgsFixture)
	if err != nil {
		t.Fatalf("Probe: %v", err)
	}
	var subs []vod.Track
	for _, tr := range info.Tracks {
		if tr.Type == vod.TrackSubtitle {
			subs = append(subs, tr)
		}
	}
	if len(subs) != 1 || subs[0].SubtitleFormat != "pgs" {
		t.Fatalf("subtitle tracks = %+v, want one with SubtitleFormat \"pgs\"", subs)
	}
	// The raw route is advertised by name beside the manifest (B4b); the
	// per-type subtitle number is 1, so the name is sub-t1.sup.
	if subs[0].RawSubtitle != "sub-t1.sup" {
		t.Errorf("raw_subtitle = %q, want sub-t1.sup", subs[0].RawSubtitle)
	}
}

// TestPGSFixtureBurnIn checks that ffmpeg draws the first caption: at 3.5 s the
// box at (760, 900) 400x80 is white, so its mean luma is far above the video
// behind it. The threshold (> 200) is well above a missing box.
func TestPGSFixtureBurnIn(t *testing.T) {
	if _, err := exec.LookPath("ffmpeg"); err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	path := pgsFixturePath(t)

	// One frame as raw luma (the Y plane of yuv420p, unscaled).
	luma := pgsRun(t, "ffmpeg", "-hide_banner", "-loglevel", "error",
		"-ss", "3.5", "-i", path,
		"-filter_complex", "[0:v][0:s:0]overlay",
		"-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "gray", "-")

	const w, h = 1920, 1080
	if len(luma) != w*h {
		t.Fatalf("frame has %d luma bytes, want %d", len(luma), w*h)
	}
	const bx, by, bw, bh = 760, 900, 400, 80
	sum := 0
	for y := by; y < by+bh; y++ {
		for x := bx; x < bx+bw; x++ {
			sum += int(luma[y*w+x])
		}
	}
	mean := float64(sum) / float64(bw*bh)
	if mean <= 200 {
		t.Fatalf("box mean luma = %.1f, want > 200 (subtitle not burned in)", mean)
	}
}
