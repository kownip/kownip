package vod_test

// End-to-end Probe tests. They drive only the public Engine and CanServe; the
// mapper's unit tests are in the root package (probe_test.go).

import (
	"bytes"
	"context"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strings"
	"testing"

	"github.com/kownip/vod"
)

func probeCorpusDir(t *testing.T) string {
	t.Helper()
	dir, err := filepath.Abs(filepath.Join("..", "corpus", "files"))
	if err != nil {
		t.Fatal(err)
	}
	return dir
}

// probeGet fetches path through the handler and requires a non-empty 200.
func probeGet(t *testing.T, h http.Handler, path string) []byte {
	t.Helper()
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "http://vod.test"+path, nil))
	if rec.Code != http.StatusOK {
		t.Fatalf("GET %s: status %d: %s", path, rec.Code, rec.Body.String())
	}
	if rec.Body.Len() == 0 {
		t.Fatalf("GET %s: empty body", path)
	}
	return rec.Body.Bytes()
}

// probeFirstURI returns the first playlist URI (the first non-comment line).
func probeFirstURI(body []byte) string {
	for _, line := range strings.Split(string(body), "\n") {
		line = strings.TrimSpace(line)
		if line != "" && !strings.HasPrefix(line, "#") {
			return line
		}
	}
	return ""
}

var (
	probeAttrRe = regexp.MustCompile(`(?:initialization|media)="([^"]*)"`)
	probeRepRe  = regexp.MustCompile(`(?s)<Representation[^>]*\bid="([^"]+)"`)
)

// TestNoCuesServesLikeAnMKV is the end-to-end G6 contract: Probe describes
// the pipe-written fixture and every protocol serves a manifest whose listed
// playlist, init and first segment are real non-empty bodies. The normal MKV
// with the same streams is the reference for the media shape.
func TestNoCuesServesLikeAnMKV(t *testing.T) {
	dir := probeCorpusDir(t)
	const name = "avc_aac_nocues.mkv"
	if _, err := os.Stat(filepath.Join(dir, name)); err != nil {
		t.Skipf("corpus file missing: %v", err)
	}
	e, err := vod.New(vod.Options{Root: dir})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	h := e.Handler()

	info, err := e.Probe(context.Background(), name)
	if err != nil {
		t.Fatalf("Probe: %v", err)
	}
	if info.Container != "matroska" || info.DurationMS == 0 || len(info.Tracks) != 2 {
		t.Fatalf("Probe = container %q, %d ms, %d tracks", info.Container, info.DurationMS, len(info.Tracks))
	}

	for _, proto := range []string{"hls", "hlsfmp4"} {
		master := probeGet(t, h, "/"+proto+"/"+name+"/master.m3u8")
		playlist := probeFirstURI(master)
		if playlist == "" {
			t.Fatalf("%s master lists no playlist: %s", proto, master)
		}
		media := probeGet(t, h, "/"+proto+"/"+name+"/"+playlist)
		first := probeFirstURI(media)
		if first == "" {
			t.Fatalf("%s playlist lists no segment: %s", proto, media)
		}
		segBody := probeGet(t, h, "/"+proto+"/"+name+"/"+first)
		// The same streams in avc_aac.mkv must produce the same segment
		// sample bytes: the G6 fallback must not shift the timeline.
		if _, err := os.Stat(filepath.Join(dir, "avc_aac.mkv")); err == nil {
			refBody := probeGet(t, h, "/"+proto+"/avc_aac.mkv/"+first)
			if !bytes.Equal(segBody, refBody) {
				t.Errorf("%s %s: segment bytes differ from avc_aac.mkv (%d vs %d bytes)",
					proto, first, len(segBody), len(refBody))
			}
		}
	}

	mpd := probeGet(t, h, "/dash/"+name+"/manifest.mpd")
	attrs := probeAttrRe.FindAllStringSubmatch(string(mpd), -1)
	rep := probeRepRe.FindStringSubmatch(string(mpd))
	if len(attrs) < 2 || rep == nil {
		t.Fatalf("DASH manifest lacks SegmentTemplate/Representation: %s", mpd)
	}
	expand := func(tpl string) string {
		tpl = strings.ReplaceAll(tpl, "$RepresentationID$", rep[1])
		tpl = strings.ReplaceAll(tpl, "$Number$", "1")
		return tpl
	}
	// attrs[0] is initialization, attrs[1] is media (document order).
	probeGet(t, h, "/dash/"+name+"/"+expand(attrs[0][1]))
	probeGet(t, h, "/dash/"+name+"/"+expand(attrs[1][1]))
}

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
	e, err := vod.New(vod.Options{Root: dir})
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

func TestProbeMP4WebVTTVerdictIsNotServable(t *testing.T) {
	info := &vod.MediaInfo{Tracks: []vod.Track{
		{Index: 0, Number: 1, Type: vod.TrackVideo, CodecName: "h264"},
		{Index: 1, Number: 1, Type: vod.TrackSubtitle, SubtitleFormat: "wvtt"},
	}}
	v, err := vod.CanServe(info, vod.Target{Protocol: vod.ProtocolHLS, Packager: vod.PackagerFMP4})
	if err != nil {
		t.Fatal(err)
	}
	if v.Tracks[1].Served || v.Tracks[1].Reason != vod.ReasonCodecUnsupportedForTarget {
		t.Errorf("MP4 wvtt verdict = %+v, want unserved codec_unsupported_for_target", v.Tracks[1])
	}
}
