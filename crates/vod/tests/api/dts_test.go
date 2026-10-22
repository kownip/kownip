package vod_test

// End-to-end task A3 regression: an ffmpeg-made Matroska with H.264 + DTS
// (no CodecPrivate for A_DTS) must probe and serve on every protocol. The
// synthesized fMP4 sample entry mirrors what ffmpeg writes for DTS-in-MP4
// (mp4a entry + esds object type 0xA9), so ffprobe must still see dts.

import (
	"bytes"
	"context"
	"encoding/json"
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

// dtsGet fetches path through the handler with a cancellable request context:
// the engine's cache lease is released when the context ends, so Close does
// not wait for it (a Background-context request would hold the lease).
func dtsGet(t *testing.T, h http.Handler, path string) []byte {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	req := httptest.NewRequest(http.MethodGet, "http://vod.test"+path, nil).WithContext(ctx)
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, req)
	if rec.Code != http.StatusOK {
		t.Fatalf("GET %s: status %d: %s", path, rec.Code, rec.Body.String())
	}
	if rec.Body.Len() == 0 {
		t.Fatalf("GET %s: empty body", path)
	}
	return rec.Body.Bytes()
}

// dtsFixture generates the H.264 + DTS MKV in a fresh directory and returns
// it with the directory holding it. ffmpeg is required (the test skips
// without it), because a hand-built DTS MKV would not prove muxer parity.
func dtsFixture(t *testing.T) (dir, name string) {
	t.Helper()
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	src := filepath.Join("tests", "corpus", "files", "avc_aac.mkv")
	if _, err := os.Stat(src); err != nil {
		t.Skipf("corpus file missing: %v", err)
	}
	dir = t.TempDir()
	name = "dts_av.mkv"
	cmd := exec.Command(ffmpeg, "-hide_banner", "-v", "error",
		"-i", src,
		"-f", "lavfi", "-i", "sine=frequency=440:duration=12:sample_rate=48000",
		"-map", "0:v:0", "-map", "1:a:0",
		"-c:v", "copy", "-c:a", "dca", "-strict", "-2", "-b:a", "768k", "-ac", "2",
		"-shortest", filepath.Join(dir, name), "-y")
	if msg, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("ffmpeg: %v: %s", err, msg)
	}
	return dir, name
}

func TestDTSProbeAndServe(t *testing.T) {
	dir, name := dtsFixture(t)
	e, err := vod.New(vod.Options{Root: dir})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	defer func() { _ = e.Close() }()

	info, err := e.Probe(context.Background(), name)
	if err != nil {
		t.Fatalf("Probe: %v", err)
	}
	if info.Container != "matroska" {
		t.Errorf("container = %q, want matroska", info.Container)
	}
	if info.DurationMS == 0 {
		t.Error("duration is zero")
	}
	var track *vod.Track
	for i := range info.Tracks {
		if info.Tracks[i].Type == vod.TrackAudio {
			track = &info.Tracks[i]
		}
	}
	if track == nil {
		t.Fatalf("no audio track in %+v", info.Tracks)
	}
	if track.CodecName != "dts" {
		t.Errorf("codec_name = %q, want dts", track.CodecName)
	}
	if track.Codec != "mp4a.a9" {
		t.Errorf("codec = %q, want mp4a.a9 (the ffmpeg DTS-in-MP4 spelling)", track.Codec)
	}
	if track.Audio == nil {
		t.Fatal("audio info is nil")
	}
	if track.Audio.SampleRate != 48000 {
		t.Errorf("sample rate = %d, want 48000", track.Audio.SampleRate)
	}
	if track.Audio.Channels != 2 {
		t.Errorf("channels = %d, want 2", track.Audio.Channels)
	}
	// 768000 is the core header's declared rate; the frame-size estimate that
	// fillBitrate would otherwise produce differs, so this proves the engine
	// derived it from the first frame (streaming path, no window retained).
	if track.BitrateBPS != 768000 {
		t.Errorf("track bitrate = %d, want 768000 from the first core frame", track.BitrateBPS)
	}

	h := e.Handler()

	// HLS MPEG-TS: the master must list the audio in CODECS and every URI it
	// names must be servable through to the first segment.
	master := dtsGet(t, h, "/hls/"+name+"/master.m3u8")
	if !strings.Contains(string(master), "mp4a.a9") {
		t.Errorf("hls master CODECS lacks mp4a.a9: %s", master)
	}
	checkDTSHLS(t, h, "/hls/", name)

	// HLS fMP4: init + fragment must decode as DTS.
	indexPath := checkDTSHLS(t, h, "/hlsfmp4/", name)
	initBody, segBody := dtsInitAndSegment(t, h, "/hlsfmp4/", name, indexPath)
	dtsFFprobe(t, name, "hlsfmp4", initBody, segBody)

	// DASH: the DASH MP4 mask in this tree does not yet include DTS (task A1
	// / backlog G3 adds it). When the capability table says the target serves
	// the audio track, the manifest must list it and init+fragment must decode
	// as DTS. When it says no, the handler must not pretend otherwise.
	verdict, err := e.CanServe(info, vod.Target{Protocol: vod.ProtocolDASH, Packager: vod.PackagerFMP4})
	if err != nil {
		t.Fatalf("CanServe: %v", err)
	}
	audioServed := false
	for _, tv := range verdict.Tracks {
		if tv.Index == track.Index {
			audioServed = tv.Served
		}
	}
	if !audioServed {
		t.Logf("DASH refuses the DTS track in this tree (task A1 / backlog G3 not merged): %+v", verdict.Tracks)
		return
	}
	manifest := dtsGet(t, h, "/dash/"+name+"/manifest.mpd")
	if !strings.Contains(string(manifest), "mp4a.a9") {
		t.Errorf("DASH manifest lacks mp4a.a9: %s", manifest)
	}
	initBody, segBody = dtsDASHInitAndSegment(t, h, name, manifest)
	dtsFFprobe(t, name, "dash", initBody, segBody)
}

var (
	dtsAdaptationRe = regexp.MustCompile(`(?s)<AdaptationSet\b.*?</AdaptationSet>`)
	dtsInitRe       = regexp.MustCompile(`initialization="([^"]*)"`)
	dtsMediaRe      = regexp.MustCompile(`media="([^"]*)"`)
	dtsRepIDRe      = regexp.MustCompile(`<Representation\b[^>]*\bid="([^"]+)"`)
	dtsMapRe        = regexp.MustCompile(`#EXT-X-MAP:URI="([^"]+)"`)
)

// checkDTSHLS walks master -> index -> first segment and returns the index
// path it used.
func checkDTSHLS(t *testing.T, h http.Handler, prefix, name string) string {
	t.Helper()
	master := dtsGet(t, h, prefix+name+"/master.m3u8")
	index := probeFirstURI(master)
	if index == "" {
		t.Fatalf("%s master lists no playlist: %s", prefix, master)
	}
	media := dtsGet(t, h, prefix+name+"/"+index)
	first := probeFirstURI(media)
	if first == "" {
		t.Fatalf("%s playlist lists no segment: %s", prefix, media)
	}
	dtsGet(t, h, prefix+name+"/"+first)
	return index
}

// dtsInitAndSegment fetches the EXT-X-MAP init and the first segment of an
// fMP4 media playlist.
func dtsInitAndSegment(t *testing.T, h http.Handler, prefix, name, index string) (init, seg []byte) {
	t.Helper()
	media := dtsGet(t, h, prefix+name+"/"+index)
	m := dtsMapRe.FindSubmatch(media)
	if m == nil {
		t.Fatalf("%s playlist has no EXT-X-MAP: %s", prefix, media)
	}
	init = dtsGet(t, h, prefix+name+"/"+string(m[1]))
	first := probeFirstURI(media)
	if first == "" {
		t.Fatalf("%s playlist lists no segment: %s", prefix, media)
	}
	seg = dtsGet(t, h, prefix+name+"/"+first)
	return init, seg
}

// dtsDASHInitAndSegment expands every AdaptationSet's SegmentTemplate for its
// Representations and returns the AUDIO init and first fragment.
func dtsDASHInitAndSegment(t *testing.T, h http.Handler, name string, manifest []byte) (init, seg []byte) {
	t.Helper()
	for _, set := range dtsAdaptationRe.FindAll(manifest, -1) {
		im := dtsInitRe.FindSubmatch(set)
		mm := dtsMediaRe.FindSubmatch(set)
		if im == nil || mm == nil {
			continue
		}
		if !strings.Contains(string(set), `mimeType="audio/mp4"`) {
			continue
		}
		rep := dtsRepIDRe.FindSubmatch(set)
		if rep == nil {
			t.Fatalf("audio AdaptationSet has no Representation: %s", set)
		}
		expand := func(tpl []byte) string {
			s := strings.ReplaceAll(string(tpl), "$RepresentationID$", string(rep[1]))
			s = strings.ReplaceAll(s, "$Number$", "1")
			return s
		}
		return dtsGet(t, h, "/dash/"+name+"/"+expand(im[1])),
			dtsGet(t, h, "/dash/"+name+"/"+expand(mm[1]))
	}
	t.Fatalf("no audio AdaptationSet in %s", manifest)
	return nil, nil
}

// dtsFFprobe concatenates init + fragment into a temp file and requires
// ffprobe to see a dts stream. Skips without ffprobe.
func dtsFFprobe(t *testing.T, name, kind string, init, seg []byte) {
	t.Helper()
	ffprobe, err := exec.LookPath("ffprobe")
	if err != nil {
		t.Skip("ffprobe not on PATH")
	}
	path := filepath.Join(t.TempDir(), "av.mp4")
	body := append(append([]byte(nil), init...), seg...)
	if err := os.WriteFile(path, body, 0o600); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(ffprobe, "-v", "error", "-show_streams", "-of", "json", path)
	var stderr bytes.Buffer
	cmd.Stderr = &stderr
	out, err := cmd.Output()
	if err != nil {
		t.Fatalf("%s ffprobe %s: %v: %s", kind, name, err, stderr.String())
	}
	var probe struct {
		Streams []struct {
			CodecName string `json:"codec_name"`
		} `json:"streams"`
	}
	if err := json.Unmarshal(out, &probe); err != nil {
		t.Fatalf("%s ffprobe JSON: %v", kind, err)
	}
	for _, s := range probe.Streams {
		if s.CodecName == "dts" {
			return
		}
	}
	t.Fatalf("%s: ffprobe sees no dts stream in init+fragment: %s", kind, out)
}
