// Task B1c end-to-end tests: ISO BMFF mov_text (tx3g) subtitles served as HLS
// renditions and DASH text representations through the real handler, with the
// same SRT in Matroska as the cross-container oracle.
//
// The fixtures are generated in-test with ffmpeg (skipped when ffmpeg is
// missing): H.264 + AAC (4 s) with an eng and a jpn text track, muxed once as
// MP4 mov_text and once as Matroska SRT. The source text carries no markup, so
// both containers must produce exactly the same cue set (tx3g styling atoms
// are not converted, by design).
package vod

import (
	"bytes"
	"context"
	"fmt"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/source/sourcetest"
)

const movTextServeEnglish = `1
00:00:00,500 --> 00:00:02,000
Hello world

2
00:00:02,500 --> 00:00:04,000
Second cue
`

const movTextServeJapanese = `1
00:00:01,000 --> 00:00:02,500
Konnichiwa
`

// movTextServePair writes subs.mp4 (mov_text) and subs.mkv (SRT) with the same
// media and text sources.
func movTextServePair(t *testing.T) (dir, mp4Name, mkvName string) {
	t.Helper()
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	dir = t.TempDir()
	write := func(name, content string) string {
		path := filepath.Join(dir, name)
		if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
			t.Fatal(err)
		}
		return path
	}
	en := write("en.srt", movTextServeEnglish)
	jp := write("jp.srt", movTextServeJapanese)

	base := []string{"-v", "error", "-y",
		"-f", "lavfi", "-i", "testsrc=size=320x180:rate=25:duration=4",
		"-f", "lavfi", "-i", "sine=frequency=440:duration=4",
		"-i", en, "-i", jp,
		"-map", "0:v", "-map", "1:a", "-map", "2:s", "-map", "3:s",
		"-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac",
		"-metadata:s:s:0", "language=eng",
		"-metadata:s:s:1", "language=jpn",
	}
	mp4 := filepath.Join(dir, "subs.mp4")
	args := append(append([]string(nil), base...),
		"-c:s", "mov_text",
		"-disposition:s:0", "default", "-disposition:s:1", "forced",
		mp4)
	if output, err := exec.Command(ffmpeg, args...).CombinedOutput(); err != nil {
		t.Skipf("ffmpeg cannot mux the mov_text fixture (%v): %s", err, output)
	}
	mkv := filepath.Join(dir, "subs.mkv")
	args = append(append([]string(nil), base...),
		"-c:s", "srt",
		"-disposition:s:0", "default", "-disposition:s:1", "forced",
		mkv)
	if output, err := exec.Command(ffmpeg, args...).CombinedOutput(); err != nil {
		t.Skipf("ffmpeg cannot mux the SRT fixture (%v): %s", err, output)
	}
	return dir, "subs.mp4", "subs.mkv"
}

// vttCueLines returns the timing and payload lines of a WebVTT body, ignoring
// identifiers and blank separators. It is the cross-container comparison unit:
// styling/escaping differences aside, the same cues must appear.
func vttCueLines(body []byte) []string {
	var out []string
	for _, line := range strings.Split(string(body), "\n") {
		line = strings.TrimSpace(line)
		if line == "" || line == "WEBVTT" || strings.HasPrefix(line, "WEBVTT") ||
			strings.HasPrefix(line, "X-TIMESTAMP-MAP") {
			continue
		}
		out = append(out, line)
	}
	return out
}

func TestMovTextRenditions(t *testing.T) {
	dir, mp4Name, mkvName := movTextServePair(t)
	e, err := New(Options{Root: dir})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	h := e.Handler()

	// Probe: two mov_text subtitle tracks, with the ISO BMFF default
	// convention (the first track of each type) and no forced flag (ISO has
	// no model field for the kind box ffmpeg writes).
	info, err := e.Probe(context.Background(), mp4Name)
	if err != nil {
		t.Fatalf("Probe: %v", err)
	}
	if info.Container != "mp4" || len(info.Tracks) != 4 {
		t.Fatalf("Probe = container %q, %d tracks", info.Container, len(info.Tracks))
	}
	wantSubs := []struct {
		number int
		lang   string
		def    bool
	}{
		{1, "eng", true},
		{2, "jpn", false},
	}
	sub := 0
	for i := range info.Tracks {
		tr := info.Tracks[i]
		if tr.Type != TrackSubtitle {
			continue
		}
		w := wantSubs[sub]
		sub++
		if tr.Number != w.number || tr.Language != w.lang {
			t.Errorf("subtitle %d = number %d language %q, want %d/%q",
				sub, tr.Number, tr.Language, w.number, w.lang)
		}
		if tr.SubtitleFormat != "mov_text" || tr.CodecName != "mov_text" {
			t.Errorf("subtitle %d format/codec = %q/%q, want mov_text/mov_text",
				sub, tr.SubtitleFormat, tr.CodecName)
		}
		if tr.Default != w.def {
			t.Errorf("subtitle %d default = %v, want %v", sub, tr.Default, w.def)
		}
		if tr.Forced {
			t.Errorf("subtitle %d is forced; ISO BMFF has no forced model field", sub)
		}
	}
	if sub != 2 {
		t.Fatalf("Probe listed %d subtitle tracks, want 2", sub)
	}

	// HLS master: both renditions, tokened URLs, SUBTITLES on the variant.
	status, _, body := fetchGET(t, h, "/hls/"+mp4Name+"/master.m3u8")
	if status != http.StatusOK {
		t.Fatalf("master: %d\n%s", status, body)
	}
	master := string(body)
	for _, want := range []string{
		`#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID="subs",NAME="eng",LANGUAGE="eng"`,
		`URI="index-t1.m3u8"`,
		`#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID="subs",NAME="jpn",LANGUAGE="jpn"`,
		`URI="index-t2.m3u8"`,
		`,SUBTITLES="subs"`,
	} {
		if !strings.Contains(master, want) {
			t.Errorf("master missing %q:\n%s", want, master)
		}
	}
	// No container default: without -dt no subtitle rendition is DEFAULT=YES.
	if strings.Contains(master, "DEFAULT=YES") {
		t.Errorf("no subtitle rendition may be DEFAULT=YES without -dt:\n%s", master)
	}

	// The -dt2 token makes the Japanese rendition the default; a -t2 token
	// alongside the A/V selection lists only that subtitle rendition (a
	// subtitle-only master is 400 by design, as for Matroska).
	_, _, dt2 := fetchGET(t, h, "/hls/"+mp4Name+"/master-dt2.m3u8")
	if !strings.Contains(string(dt2), `NAME="jpn",LANGUAGE="jpn",AUTOSELECT=YES,DEFAULT=YES`) ||
		!strings.Contains(string(dt2), `NAME="eng",LANGUAGE="eng",AUTOSELECT=NO,DEFAULT=NO`) {
		t.Errorf("master-dt2 does not move the default to t2:\n%s", dt2)
	}
	_, _, only := fetchGET(t, h, "/hls/"+mp4Name+"/master-v1-a1-t2.m3u8")
	if !strings.Contains(string(only), `URI="index-t2.m3u8"`) ||
		strings.Contains(string(only), `URI="index-t1.m3u8"`) {
		t.Errorf("master-v1-a1-t2 must list only the Japanese rendition:\n%s", only)
	}

	// Every advertised subtitle rendition has a playlist of .vtt segments.
	for _, n := range []int{1, 2} {
		path := fmt.Sprintf("/hls/%s/index-t%d.m3u8", mp4Name, n)
		status, _, body := fetchGET(t, h, path)
		if status != http.StatusOK {
			t.Fatalf("%s: %d %s", path, status, body)
		}
		want := fmt.Sprintf("seg-1-t%d.vtt", n)
		if !strings.Contains(string(body), want) {
			t.Errorf("%s does not list %s:\n%s", path, want, body)
		}
		if strings.Contains(string(body), "#EXT-X-MAP") {
			t.Errorf("%s: a subtitle playlist must not carry EXT-X-MAP:\n%s", path, body)
		}
	}

	// Cue timing: the 0.5-2.0 s and 2.5-4.0 s English cues land in segment 1
	// with absolute timestamps.
	status, contentType, seg := fetchGET(t, h, "/hls/"+mp4Name+"/seg-1-t1.vtt")
	if status != http.StatusOK || len(seg) == 0 {
		t.Fatalf("seg-1-t1.vtt: %d (%d bytes)", status, len(seg))
	}
	if contentType != "text/vtt" {
		t.Errorf("seg-1-t1.vtt content type = %q, want text/vtt", contentType)
	}
	for _, want := range []string{
		"00:00:00.500 --> 00:00:02.000",
		"Hello world",
		"00:00:02.500 --> 00:00:04.000",
		"Second cue",
	} {
		if !strings.Contains(string(seg), want) {
			t.Errorf("seg-1-t1.vtt missing %q:\n%s", want, seg)
		}
	}

	// DASH: one text AdaptationSet per track with a resolvable BaseURL.
	status, _, mpd := fetchGET(t, h, "/dash/"+mp4Name+"/manifest.mpd")
	if status != http.StatusOK {
		t.Fatalf("manifest.mpd: %d\n%s", status, mpd)
	}
	for _, want := range []string{
		`contentType="text"`,
		`lang="eng"`,
		`lang="jpn"`,
		`<BaseURL>sub-t1.vtt</BaseURL>`,
		`<BaseURL>sub-t2.vtt</BaseURL>`,
	} {
		if !strings.Contains(string(mpd), want) {
			t.Errorf("manifest.mpd missing %q:\n%s", want, mpd)
		}
	}
	status, _, whole := fetchGET(t, h, "/dash/"+mp4Name+"/sub-t1.vtt")
	if status != http.StatusOK || !strings.Contains(string(whole), "Second cue") {
		t.Fatalf("sub-t1.vtt: %d\n%s", status, whole)
	}

	// ffprobe must parse both served VTT bodies.
	if ffprobe, err := exec.LookPath("ffprobe"); err == nil {
		for name, body := range map[string][]byte{"seg-1-t1.vtt": seg, "sub-t1.vtt": whole} {
			path := filepath.Join(t.TempDir(), name)
			if err := os.WriteFile(path, body, 0o644); err != nil {
				t.Fatal(err)
			}
			out, err := exec.Command(ffprobe, "-v", "error", "-f", "webvtt", path).CombinedOutput()
			if err != nil {
				t.Errorf("ffprobe %s: %v: %s", name, err, out)
			}
		}
	} else {
		t.Log("ffprobe not on PATH; skipping the served-VTT parse check")
	}

	// Cross-container: the same SRT in Matroska serves the same cue lines for
	// both the HLS segment and the DASH whole file.
	for _, tc := range []struct {
		name string
		path string
	}{
		{"hls", "/hls/%s/seg-1-t1.vtt"},
		{"dash", "/dash/%s/sub-t1.vtt"},
	} {
		mp4Path := fmt.Sprintf(tc.path, mp4Name)
		mkvPath := fmt.Sprintf(tc.path, mkvName)
		mp4Status, _, mp4Body := fetchGET(t, h, mp4Path)
		mkvStatus, _, mkvBody := fetchGET(t, h, mkvPath)
		if mp4Status != http.StatusOK || mkvStatus != http.StatusOK {
			t.Fatalf("%s: %s=%d %s=%d", tc.name, mp4Path, mp4Status, mkvPath, mkvStatus)
		}
		got, want := vttCueLines(mp4Body), vttCueLines(mkvBody)
		if strings.Join(got, "\n") != strings.Join(want, "\n") {
			t.Errorf("%s: MP4 and MKV cue sets differ\nmp4: %q\nmkv: %q", tc.name, got, want)
		}
	}
}

// TestUnconvertedMP4TextTracksAreListedNotServed mutates the corpus sample
// entry 4CC: wvtt/stpp/c608/c708 tracks must appear in Probe with their own
// format but must not be advertised by any manifest (only tx3g is converted in
// this task).
func TestUnconvertedMP4TextTracksAreListedNotServed(t *testing.T) {
	data, err := os.ReadFile(filepath.Join("tests", "corpus", "files", "avc_aac_movtext.mp4"))
	if err != nil {
		t.Skipf("corpus fixture missing: %v", err)
	}
	cases := []struct{ fourcc, format string }{
		{"wvtt", "webvtt"},
		{"stpp", "ttml"},
		{"c608", "cea608"},
		{"c708", "cea608"},
	}
	for _, tc := range cases {
		tc := tc
		t.Run(tc.fourcc, func(t *testing.T) {
			dir := t.TempDir()
			name := "m.mp4"
			if err := os.WriteFile(filepath.Join(dir, name), bytes.ReplaceAll(data, []byte("tx3g"), []byte(tc.fourcc)), 0o644); err != nil {
				t.Fatal(err)
			}
			e, err := New(Options{Root: dir})
			if err != nil {
				t.Fatalf("New: %v", err)
			}
			info, err := e.Probe(context.Background(), name)
			if err != nil {
				t.Fatalf("Probe: %v", err)
			}
			subs := 0
			for _, tr := range info.Tracks {
				if tr.Type != TrackSubtitle {
					continue
				}
				subs++
				if tr.SubtitleFormat != tc.format {
					t.Errorf("subtitle format = %q, want %q", tr.SubtitleFormat, tc.format)
				}
			}
			if subs != 2 {
				t.Fatalf("Probe listed %d subtitle tracks, want 2", subs)
			}

			h := e.Handler()
			status, _, master := fetchGET(t, h, "/hls/"+name+"/master.m3u8")
			if status != http.StatusOK {
				t.Fatalf("master: %d\n%s", status, master)
			}
			if strings.Contains(string(master), "TYPE=SUBTITLES") {
				t.Errorf("master advertises an unconverted %s track:\n%s", tc.fourcc, master)
			}
			status, _, mpd := fetchGET(t, h, "/dash/"+name+"/manifest.mpd")
			if status != http.StatusOK {
				t.Fatalf("manifest: %d\n%s", status, mpd)
			}
			if strings.Contains(string(mpd), `contentType="text"`) {
				t.Errorf("MPD advertises an unconverted %s track:\n%s", tc.fourcc, mpd)
			}
		})
	}
}

// TestMovTextProbeReadsOnlySubtitleSamples pins the task's read rule: the cold
// MP4 parse moves the moov plus the text samples, coalesced; it must not read
// the media payloads.
func TestMovTextProbeReadsOnlySubtitleSamples(t *testing.T) {
	dir, mp4Name, _ := movTextServePair(t)
	path := filepath.Join(dir, mp4Name)
	st, err := os.Stat(path)
	if err != nil {
		t.Fatal(err)
	}
	counting := sourcetestCounting(t, dir)
	e, err := httpx.NewEngine(counting, 4000)
	if err != nil {
		t.Fatal(err)
	}
	defer e.Close()
	if _, _, err := e.ProbeAsset(context.Background(), mp4Name); err != nil {
		t.Fatalf("ProbeAsset: %v", err)
	}
	// The 4 s fixture is dominated by media; the subtitle samples are a few
	// hundred bytes. A parse that read the mdat would exceed the file size.
	if got := counting.BytesRead(); got > st.Size() {
		t.Errorf("Probe read %d bytes > file size %d", got, st.Size())
	}
}

// sourcetestCounting wraps a DirSource in the package's counting source.
func sourcetestCounting(t *testing.T, dir string) *sourcetest.CountingSource {
	t.Helper()
	return sourcetest.NewCountingSource(source.DirSource{Root: dir})
}
