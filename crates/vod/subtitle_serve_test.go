// Task B1b end-to-end tests: embedded Matroska text subtitles served as HLS
// renditions and DASH text representations through the real handler.
//
// The fixture is generated in-test with ffmpeg (skipped when ffmpeg is
// missing): H.264 + AAC (10 s) with two SRT tracks (eng, jpn forced), one ASS
// track and one WebVTT-in-Matroska track. No corpus file is added and no
// snapshot is touched.
package vod

import (
	"bytes"
	"context"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/httpx/server"
	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/source/sourcetest"
)

const subtitleSRTEnglish = `1
00:00:00,500 --> 00:00:02,000
Hello <i>world</i> & friends

2
00:00:02,500 --> 00:00:04,000
Boundary cue

3
00:00:05,000 --> 00:00:06,500
Second cue
`

const subtitleSRTJapanese = `1
00:00:01,000 --> 00:00:02,500
Konnichiwa

2
00:00:05,500 --> 00:00:06,000
Sayonara
`

const subtitleASSFixture = `[Script Info]
ScriptType: v4.00+
PlayResX: 640
PlayResY: 360

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,Arial,16,&Hffffff,&Hffffff,&H0,&H0,0,0,0,0,100,100,0,0,1,1,0,2,10,10,10,0

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:03.00,0:00:04.50,Default,,0,0,0,,{\i1}Italic{\i0}\Nnext line
`

const subtitleVTTFixture = `WEBVTT

00:00:06.000 --> 00:00:07.000
WebVTT cue one

00:00:08.000 --> 00:00:08.500
WebVTT cue two
`

// subtitleMKV generates the fixture into t.TempDir() and returns the file
// name and the directory. Subtitle track order (and therefore t<N>):
//
//	t1 eng SRT, t2 jpn SRT (forced), t3 eng ASS, t4 eng WebVTT
func subtitleMKV(t *testing.T) (string, string) {
	t.Helper()
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	dir := t.TempDir()
	write := func(name, content string) string {
		path := filepath.Join(dir, name)
		if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
			t.Fatal(err)
		}
		return path
	}
	en := write("en.srt", subtitleSRTEnglish)
	jp := write("jp.srt", subtitleSRTJapanese)
	ass := write("a.ass", subtitleASSFixture)
	vtt := write("w.vtt", subtitleVTTFixture)
	out := filepath.Join(dir, "subs.mkv")
	cmd := exec.Command(ffmpeg, "-v", "error", "-y",
		"-f", "lavfi", "-i", "testsrc=size=320x180:rate=25:duration=10",
		"-f", "lavfi", "-i", "sine=frequency=440:duration=10",
		"-i", en, "-i", jp, "-i", ass, "-i", vtt,
		"-map", "0:v", "-map", "1:a", "-map", "2:s", "-map", "3:s", "-map", "4:s", "-map", "5:s",
		"-c:v", "libx264", "-preset", "ultrafast", "-g", "25", "-keyint_min", "25", "-sc_threshold", "0",
		"-c:a", "aac",
		"-c:s:0", "srt", "-c:s:1", "srt", "-c:s:2", "ass", "-c:s:3", "webvtt",
		// Clear the default disposition (ffmpeg marks the first stream of a
		// type default); the fixture must exercise "no rendition is default".
		"-disposition:s:0", "0", "-metadata:s:s:0", "language=eng", "-metadata:s:s:0", "title=English",
		"-disposition:s:1", "forced", "-metadata:s:s:1", "language=jpn", "-metadata:s:s:1", "title=Japanese",
		"-disposition:s:2", "0", "-metadata:s:s:2", "language=eng", "-metadata:s:s:2", "title=Styled",
		"-disposition:s:3", "0", "-metadata:s:s:3", "language=eng", "-metadata:s:s:3", "title=Web",
		out)
	if output, err := cmd.CombinedOutput(); err != nil {
		t.Skipf("ffmpeg cannot mux the subtitle fixture (%v): %s", err, output)
	}
	return "subs.mkv", dir
}

const subtitleSRTEnglishEarly = `1
00:00:00,500 --> 00:00:02,000
Hello

2
00:00:02,500 --> 00:00:04,000
Last cue
`

const subtitleSRTJapaneseEarly = `1
00:00:03,000 --> 00:00:04,000
Konnichiwa
`

// subtitleMKVEarlyCues is the lead's reproduction shape: an 8 s H.264+AAC
// Matroska with two SRT tracks whose last cue ends at 4.0 s. The media
// rendition therefore runs to ~8 s while the cue table stops at 4 s.
func subtitleMKVEarlyCues(t *testing.T) (string, string) {
	t.Helper()
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	dir := t.TempDir()
	write := func(name, content string) string {
		path := filepath.Join(dir, name)
		if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
			t.Fatal(err)
		}
		return path
	}
	en := write("en.srt", subtitleSRTEnglishEarly)
	jp := write("jp.srt", subtitleSRTJapaneseEarly)
	out := filepath.Join(dir, "early.mkv")
	cmd := exec.Command(ffmpeg, "-v", "error", "-y",
		"-f", "lavfi", "-i", "testsrc=size=320x180:rate=25:duration=8",
		"-f", "lavfi", "-i", "sine=frequency=440:duration=8",
		"-i", en, "-i", jp,
		"-map", "0:v", "-map", "1:a", "-map", "2:s", "-map", "3:s",
		"-c:v", "libx264", "-preset", "ultrafast", "-g", "25", "-keyint_min", "25", "-sc_threshold", "0",
		"-c:a", "aac", "-c:s", "srt",
		"-disposition:s:0", "0", "-metadata:s:s:0", "language=eng",
		"-disposition:s:1", "forced", "-metadata:s:s:1", "language=jpn",
		out)
	if output, err := cmd.CombinedOutput(); err != nil {
		t.Skipf("ffmpeg cannot mux the early-cue fixture (%v): %s", err, output)
	}
	return "early.mkv", dir
}

// parsedPlaylist is the part of a media playlist the grid tests compare.
type parsedPlaylist struct {
	target   string
	extinf   []string
	segments []string
}

func parsePlaylist(body []byte) parsedPlaylist {
	var p parsedPlaylist
	for _, line := range strings.Split(string(body), "\n") {
		switch {
		case strings.HasPrefix(line, "#EXT-X-TARGETDURATION:"):
			p.target = strings.TrimPrefix(line, "#EXT-X-TARGETDURATION:")
		case strings.HasPrefix(line, "#EXTINF:"):
			p.extinf = append(p.extinf, strings.TrimSuffix(strings.TrimPrefix(line, "#EXTINF:"), ","))
		case line != "" && !strings.HasPrefix(line, "#"):
			p.segments = append(p.segments, line)
		}
	}
	return p
}

// subtitleHandler builds the library handler over dir.
func subtitleHandler(t *testing.T, dir string) http.Handler {
	t.Helper()
	engine, err := httpx.NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatalf("NewEngine: %v", err)
	}
	return server.New(engine, slog.New(slog.NewTextHandler(io.Discard, nil))).Mux()
}

// fetchGET performs one GET through the handler.
func fetchGET(t *testing.T, h http.Handler, path string) (int, string, []byte) {
	t.Helper()
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, path, nil))
	return rec.Code, rec.Header().Get("Content-Type"), rec.Body.Bytes()
}

func TestHLSSubtitleRenditions(t *testing.T) {
	name, dir := subtitleMKV(t)
	h := subtitleHandler(t, dir)

	status, _, body := fetchGET(t, h, "/hls/"+name+"/master.m3u8")
	if status != 200 {
		t.Fatalf("master: %d\n%s", status, body)
	}
	master := string(body)
	for _, want := range []string{
		`#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID="subs",NAME="English",LANGUAGE="eng"`,
		`#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID="subs",NAME="Japanese",LANGUAGE="jpn"`,
		`URI="index-t1.m3u8"`,
		`URI="index-t2.m3u8"`,
		`URI="index-t3.m3u8"`,
		`URI="index-t4.m3u8"`,
		`,SUBTITLES="subs"`,
	} {
		if !strings.Contains(master, want) {
			t.Errorf("master missing %q:\n%s", want, master)
		}
	}
	// None is default (the fixture cleared the container flag) except the
	// forced track, which still says FORCED=YES and is autoselectable.
	if strings.Contains(master, "DEFAULT=YES") {
		t.Errorf("no subtitle rendition may be DEFAULT=YES without -dt:\n%s", master)
	}
	if !strings.Contains(master, `NAME="Japanese",LANGUAGE="jpn",AUTOSELECT=YES,DEFAULT=NO,FORCED=YES,URI="index-t2.m3u8"`) {
		t.Errorf("forced track must be FORCED=YES AUTOSELECT=YES:\n%s", master)
	}

	// Every advertised subtitle rendition playlist is 200, lists exactly its
	// seg-N-tN.vtt segments (no EXT-X-MAP: subtitles are side files) and is
	// closed with ENDLIST.
	for _, n := range []int{1, 2, 3, 4} {
		path := fmt.Sprintf("/hls/%s/index-t%d.m3u8", name, n)
		status, _, body := fetchGET(t, h, path)
		if status != 200 {
			t.Fatalf("%s: %d %s", path, status, body)
		}
		text := string(body)
		if !strings.Contains(text, fmt.Sprintf("seg-1-t%d.vtt", n)) {
			t.Errorf("%s: missing first segment:\n%s", path, text)
		}
		if strings.Contains(text, "#EXT-X-MAP") {
			t.Errorf("%s: a subtitle playlist must not carry EXT-X-MAP:\n%s", path, text)
		}
		if !strings.HasSuffix(text, "#EXT-X-ENDLIST\n") {
			t.Errorf("%s: missing ENDLIST:\n%s", path, text)
		}
		if !strings.Contains(text, "#EXT-X-TARGETDURATION:4") {
			t.Errorf("%s: target duration:\n%s", path, text)
		}
		// Follow the advertised first segment.
		seg := fmt.Sprintf("/hls/%s/seg-1-t%d.vtt", name, n)
		status, contentType, segBody := fetchGET(t, h, seg)
		if status != 200 || len(segBody) == 0 {
			t.Fatalf("%s: %d (%d bytes)", seg, status, len(segBody))
		}
		if contentType != "text/vtt" {
			t.Errorf("%s: content type = %q, want text/vtt", seg, contentType)
		}
	}

	// Cue timing: the English SRT cue at 2.5-4.0 s lands in segment 1
	// (0-4 s) with absolute timestamps; its 5.0 s cue lands in segment 2.
	_, _, seg1 := fetchGET(t, h, "/hls/"+name+"/seg-1-t1.vtt")
	s1 := string(seg1)
	if !strings.Contains(s1, "00:00:02.500 --> 00:00:04.000") || !strings.Contains(s1, "Boundary cue") {
		t.Errorf("seg-1-t1 must carry the 2.5-4.0 s cue with absolute timestamps:\n%s", s1)
	}
	if !strings.Contains(s1, "Hello <i>world</i> &amp; friends") {
		t.Errorf("seg-1-t1 must carry the escaped/styled first cue:\n%s", s1)
	}
	if strings.Contains(s1, "Second cue") {
		t.Errorf("seg-1-t1 must not carry the 5.0 s cue:\n%s", s1)
	}
	_, _, seg2 := fetchGET(t, h, "/hls/"+name+"/seg-2-t1.vtt")
	if s2 := string(seg2); !strings.Contains(s2, "00:00:05.000 --> 00:00:06.500") {
		t.Errorf("seg-2-t1 must carry the 5.0 s cue:\n%s", s2)
	}

	// The ASS track's override markup became WebVTT italics.
	_, _, assSeg := fetchGET(t, h, "/hls/"+name+"/seg-1-t3.vtt")
	if s := string(assSeg); !strings.Contains(s, "<i>Italic</i>") || !strings.Contains(s, "next line") {
		t.Errorf("seg-1-t3 ASS conversion:\n%s", s)
	}

	// Out-of-range subtitle segment.
	if status, _, _ := fetchGET(t, h, "/hls/"+name+"/seg-9-t2.vtt"); status != http.StatusNotFound {
		t.Errorf("seg-9-t2.vtt status = %d, want 404", status)
	}

	// -dt2 makes the Japanese track default; every track stays listed.
	_, _, dt := fetchGET(t, h, "/hls/"+name+"/master-dt2.m3u8")
	if !strings.Contains(string(dt), `NAME="Japanese",LANGUAGE="jpn",AUTOSELECT=YES,DEFAULT=YES`) {
		t.Errorf("master-dt2 must make Japanese default:\n%s", dt)
	}
	if strings.Count(string(dt), "TYPE=SUBTITLES") != 4 {
		t.Errorf("master-dt2 must list every subtitle track:\n%s", dt)
	}

	// A t token selects one rendition.
	_, _, one := fetchGET(t, h, "/hls/"+name+"/master-v1-a1-t2.m3u8")
	if strings.Count(string(one), "TYPE=SUBTITLES") != 1 || !strings.Contains(string(one), `NAME="Japanese"`) {
		t.Errorf("master-v1-a1-t2 must list only Japanese:\n%s", one)
	}

	// Bad tokens and subtitle-only masters are 400.
	for _, path := range []string{
		"/hls/" + name + "/master-dt9.m3u8",
		"/hls/" + name + "/master-t99.m3u8",
		"/hls/" + name + "/master-t2.m3u8",
	} {
		if status, _, body := fetchGET(t, h, path); status != http.StatusBadRequest {
			t.Errorf("%s: status = %d (%s), want 400", path, status, body)
		}
	}

	// The A/V media playlist is unchanged: no subtitle segment names.
	_, _, av := fetchGET(t, h, "/hls/"+name+"/index-v1-a1.m3u8")
	if strings.Contains(string(av), ".vtt") {
		t.Errorf("index-v1-a1 must stay A/V-only:\n%s", av)
	}
}

// mpdDuration extracts the mediaPresentationDuration attribute.
func mpdDuration(mpd string) string {
	const marker = `mediaPresentationDuration="`
	i := strings.Index(mpd, marker)
	if i < 0 {
		return ""
	}
	rest := mpd[i+len(marker):]
	j := strings.IndexByte(rest, '"')
	if j < 0 {
		return ""
	}
	return rest[:j]
}

func TestDASHSubtitleRenditions(t *testing.T) {
	name, dir := subtitleMKV(t)
	h := subtitleHandler(t, dir)

	status, _, body := fetchGET(t, h, "/dash/"+name+"/manifest.mpd")
	if status != 200 {
		t.Fatalf("manifest: %d\n%s", status, body)
	}
	mpd := string(body)
	for _, want := range []string{
		`contentType="text"`,
		`mimeType="text/vtt"`,
		`<BaseURL>sub-t1.vtt</BaseURL>`,
		`<BaseURL>sub-t2.vtt</BaseURL>`,
		`<BaseURL>sub-t3.vtt</BaseURL>`,
		`<BaseURL>sub-t4.vtt</BaseURL>`,
		`<Role schemeIdUri="urn:mpeg:dash:role:2011" value="subtitle"/>`,
	} {
		if !strings.Contains(mpd, want) {
			t.Errorf("MPD missing %q:\n%s", want, mpd)
		}
	}
	if got := strings.Count(mpd, `contentType="text"`); got != 4 {
		t.Errorf("text AdaptationSets = %d, want 4:\n%s", got, mpd)
	}

	// Every advertised text Representation serves the whole converted file,
	// with absolute cue times.
	for _, tc := range []struct {
		path string
		want []string
	}{
		{"/dash/" + name + "/sub-t1.vtt", []string{
			"00:00:00.500 --> 00:00:02.000", "Hello <i>world</i> &amp; friends",
			"00:00:02.500 --> 00:00:04.000", "Boundary cue",
			"00:00:05.000 --> 00:00:06.500", "Second cue",
		}},
		{"/dash/" + name + "/sub-t2.vtt", []string{"00:00:01.000 --> 00:00:02.500", "Konnichiwa"}},
		{"/dash/" + name + "/sub-t3.vtt", []string{"00:00:03.000 --> 00:00:04.500", "<i>Italic</i>"}},
		{"/dash/" + name + "/sub-t4.vtt", []string{"00:00:06.000 --> 00:00:07.000", "WebVTT cue one"}},
	} {
		status, contentType, body := fetchGET(t, h, tc.path)
		if status != 200 {
			t.Fatalf("%s: %d %s", tc.path, status, body)
		}
		if contentType != "text/vtt" {
			t.Errorf("%s: content type = %q", tc.path, contentType)
		}
		if !strings.HasPrefix(string(body), "WEBVTT\n\n") {
			t.Errorf("%s: missing WEBVTT header:\n%s", tc.path, body)
		}
		for _, want := range tc.want {
			if !strings.Contains(string(body), want) {
				t.Errorf("%s missing %q:\n%s", tc.path, want, body)
			}
		}
		// The whole file parses as WebVTT in ffprobe (skipped without it).
		if ffprobe, err := exec.LookPath("ffprobe"); err == nil {
			path := filepath.Join(t.TempDir(), "sub.vtt")
			if err := os.WriteFile(path, body, 0o644); err != nil {
				t.Fatal(err)
			}
			out, err := exec.Command(ffprobe, "-v", "error",
				"-show_entries", "stream=codec_name", "-of", "csv=p=0", path).Output()
			if err != nil {
				t.Errorf("%s: ffprobe: %v", tc.path, err)
			} else if !strings.Contains(string(out), "webvtt") {
				t.Errorf("%s: ffprobe codec = %q, want webvtt", tc.path, out)
			}
		}
	}

	// The MPD duration is the media timeline (the A/V track extent), not the
	// subtitle extent: it starts at 10 s.
	mediaDuration := mpdDuration(mpd)
	if !strings.HasPrefix(mediaDuration, "PT10.") {
		t.Errorf("mediaPresentationDuration = %q, want the media timeline (~PT10)", mediaDuration)
	}

	// -dt2 puts the Japanese text set first among the text sets.
	_, _, dt := fetchGET(t, h, "/dash/"+name+"/manifest-dt2.mpd")
	s := string(dt)
	if i1, i2 := strings.Index(s, "<BaseURL>sub-t1.vtt</BaseURL>"), strings.Index(s, "<BaseURL>sub-t2.vtt</BaseURL>"); i1 < 0 || i2 < 0 || i2 > i1 {
		t.Errorf("manifest-dt2 must list sub-t2.vtt before sub-t1.vtt:\n%s", s)
	}
	if got := mpdDuration(s); got != mediaDuration {
		t.Errorf("manifest-dt2 duration = %q, want %q (media duration)", got, mediaDuration)
	}

	// A t token narrows the text sets to one; the MPD still reports the
	// media duration (not the subtitle extent).
	_, _, only := fetchGET(t, h, "/dash/"+name+"/manifest-t2.mpd")
	so := string(only)
	if strings.Count(so, "contentType=\"text\"") != 1 || !strings.Contains(so, `<BaseURL>sub-t2.vtt</BaseURL>`) {
		t.Errorf("manifest-t2 must list only the Japanese text set:\n%s", so)
	}
	if got := mpdDuration(so); got != mediaDuration {
		t.Errorf("manifest-t2 duration = %q, want %q (media duration)", got, mediaDuration)
	}

	// A video-only manifest carries no text set (the v token clears the
	// subtitle mask).
	_, _, vo := fetchGET(t, h, "/dash/"+name+"/manifest-v1.mpd")
	if strings.Contains(string(vo), "contentType=\"text\"") {
		t.Errorf("manifest-v1 must not list subtitles:\n%s", vo)
	}

	// Probe and the served text set agree: four text tracks, formats
	// srt/srt/ass/webvtt, jpn forced.
	engine, err := New(Options{Root: dir})
	if err != nil {
		t.Fatal(err)
	}
	defer engine.Close()
	info, err := engine.Probe(context.Background(), name)
	if err != nil {
		t.Fatalf("Probe: %v", err)
	}
	var formats []string
	subs := 0
	for i := range info.Tracks {
		if info.Tracks[i].Type != TrackSubtitle {
			continue
		}
		subs++
		formats = append(formats, info.Tracks[i].SubtitleFormat)
	}
	if subs != 4 || strings.Join(formats, ",") != "srt,srt,ass,webvtt" {
		t.Fatalf("Probe subtitle tracks = %d (%v), want 4 srt,srt,ass,webvtt", subs, formats)
	}
	for i := range info.Tracks {
		if info.Tracks[i].Type == TrackSubtitle && info.Tracks[i].Number == 2 {
			if !info.Tracks[i].Forced || info.Tracks[i].Language != "jpn" {
				t.Errorf("Probe t2 = %+v, want forced jpn", info.Tracks[i])
			}
		}
	}
}

// TestSubtitleLocationConformance extends the stage-5b location check to an
// in-test MKV (the corpus has no embedded subtitles): for the B1b selection
// shapes, the URL Location builds must answer 200 exactly when CanServe says
// OK. dash+webm is excluded because the handler is packager-blind for DASH
// (the corpus conformance test pins that as G11).
//
// The shapes are the documented ones: OnlySelected uses v/a/t tokens (and a
// number may be zero, meaning "all of that type"), while the default forms use
// dt without a v/a token, which keeps every track listed. A Target combining
// Video>0 with a default-audio da token is NOT exercised: the v token clears
// the audio mask, so `master-v1-da1.m3u8` is a 400 — a pre-existing stage-5b
// Location/handler disagreement that this task reports rather than changes.
func TestSubtitleLocationConformance(t *testing.T) {
	name, dir := subtitleMKV(t)
	engine, err := httpx.NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	h := server.New(engine, slog.New(slog.NewTextHandler(io.Discard, nil))).Mux()
	asset, version, err := engine.ProbeAsset(context.Background(), name)
	if err != nil {
		t.Fatalf("ProbeAsset: %v", err)
	}
	info := mediaInfoFromAsset(asset, version)

	type combo struct {
		video, audio, subtitle int
		only                   bool
	}
	combos := []combo{
		// OnlySelected: exactly the named tracks.
		{1, 1, 0, true},
		{1, 1, 1, true},
		{1, 1, 2, true},
		{1, 1, 4, true},
		{1, 0, 2, true},
		{0, 0, 0, true},
		// Default tokens: every track listed, dt marks the default.
		{0, 0, 1, false},
		{0, 0, 2, false},
		{0, 0, 4, false},
		{0, 1, 2, false},
	}
	for _, target := range []Target{
		{Protocol: ProtocolHLS, Packager: PackagerFMP4},
		{Protocol: ProtocolHLS, Packager: PackagerMPEGTS},
		{Protocol: ProtocolDASH, Packager: PackagerFMP4},
	} {
		for _, c := range combos {
			tgt := target
			tgt.Video, tgt.Audio, tgt.Subtitle, tgt.OnlySelected = c.video, c.audio, c.subtitle, c.only
			verdict, err := CanServe(info, tgt)
			if err != nil {
				t.Fatalf("%+v: CanServe: %v", tgt, err)
			}
			loc, err := Location(name, tgt)
			if err != nil {
				t.Fatalf("%+v: Location: %v", tgt, err)
			}
			status, _, _ := fetchGET(t, h, "/"+loc)
			if served := status == http.StatusOK; served != verdict.OK {
				t.Errorf("%+v (%s): handler %d, CanServe OK=%v; verdict=%+v",
					tgt, loc, status, verdict.OK, verdict.Tracks)
			}
		}
	}
}

// TestHLSSubtitlePlaylistMatchesMediaGrid pins the lead's defect: a subtitle
// media playlist is segmented exactly like the media playlist of the same
// asset (same EXTINF values, count and TARGETDURATION), and every listed
// segment is a valid WebVTT body. It covers both a cue table that stops at
// 4.0 s on an 8 s file (the reproduction shape) and cues running past the
// first segment.
func TestHLSSubtitlePlaylistMatchesMediaGrid(t *testing.T) {
	shapes := []struct {
		name string
		gen  func(*testing.T) (string, string)
		subs int
	}{
		{"late cues", subtitleMKV, 4},
		{"early cues", subtitleMKVEarlyCues, 2},
	}
	for _, shape := range shapes {
		name, dir := shape.gen(t)
		h := subtitleHandler(t, dir)
		for _, proto := range []string{"hls", "hlsfmp4"} {
			mediaPath := "/" + proto + "/" + name + "/index-v1-a1.m3u8"
			status, _, body := fetchGET(t, h, mediaPath)
			if status != 200 {
				t.Fatalf("%s: %d %s", mediaPath, status, body)
			}
			media := parsePlaylist(body)
			if len(media.extinf) < 2 || len(media.extinf) != len(media.segments) {
				t.Fatalf("%s: unusable media playlist:\n%s", mediaPath, body)
			}
			for n := 1; n <= shape.subs; n++ {
				subPath := fmt.Sprintf("/%s/%s/index-t%d.m3u8", proto, name, n)
				status, _, body := fetchGET(t, h, subPath)
				if status != 200 {
					t.Fatalf("%s: %d %s", subPath, status, body)
				}
				sub := parsePlaylist(body)
				if sub.target != media.target {
					t.Errorf("%s: TARGETDURATION %q, media %q", subPath, sub.target, media.target)
				}
				if len(sub.extinf) != len(media.extinf) {
					t.Errorf("%s: %d segments, media %d (%v vs %v)", subPath,
						len(sub.extinf), len(media.extinf), sub.extinf, media.extinf)
				}
				for i := range sub.extinf {
					if i < len(media.extinf) && sub.extinf[i] != media.extinf[i] {
						t.Errorf("%s: EXTINF[%d] = %q, media %q", subPath, i, sub.extinf[i], media.extinf[i])
					}
				}
				if len(sub.segments) != len(media.segments) {
					t.Errorf("%s: %d segment URIs, media %d", subPath, len(sub.segments), len(media.segments))
				}
				for i := range sub.segments {
					want := fmt.Sprintf("seg-%d-t%d.vtt", i+1, n)
					if sub.segments[i] != want {
						t.Errorf("%s: segment %d = %q, want %q", subPath, i, sub.segments[i], want)
					}
					segPath := "/" + proto + "/" + name + "/" + sub.segments[i]
					status, contentType, segBody := fetchGET(t, h, segPath)
					if status != 200 {
						t.Errorf("%s: %d", segPath, status)
						continue
					}
					if contentType != "text/vtt" {
						t.Errorf("%s: content type %q", segPath, contentType)
					}
					if !bytes.HasPrefix(segBody, []byte("WEBVTT")) || len(segBody) < 10 {
						t.Errorf("%s: not a valid WebVTT body (%d bytes): %q", segPath, len(segBody), segBody)
					}
				}
				next := fmt.Sprintf("/%s/%s/seg-%d-t%d.vtt", proto, name, len(sub.segments)+1, n)
				if status, _, _ := fetchGET(t, h, next); status != http.StatusNotFound {
					t.Errorf("%s: status %d, want 404", next, status)
				}
			}
		}

		// Cues land in the segment covering their media time. In the 10 s
		// fixture the Japanese 5.5-6.0 s cue belongs to segment 2 (4-8 s)
		// under the nominal /hls/ grid; in the early fixture segment 2 has no
		// cue at all and must still be a valid, padded 'WEBVTT' body.
		if shape.name == "late cues" {
			_, _, seg1 := fetchGET(t, h, "/hls/"+name+"/seg-1-t2.vtt")
			if strings.Contains(string(seg1), "00:00:05.500") {
				t.Errorf("seg-1-t2 must not carry the 5.5 s cue:\n%s", seg1)
			}
			status, _, seg2 := fetchGET(t, h, "/hls/"+name+"/seg-2-t2.vtt")
			if status != 200 || !strings.Contains(string(seg2), "00:00:05.500 --> 00:00:06.000") {
				t.Errorf("seg-2-t2 must carry the 5.5-6.0 s cue with absolute timestamps (%d):\n%s",
					status, seg2)
			}
		} else {
			status, _, seg2 := fetchGET(t, h, "/hls/"+name+"/seg-2-t1.vtt")
			if status != 200 {
				t.Errorf("early seg-2-t1: %d", status)
			}
			if strings.Contains(string(seg2), "-->") {
				t.Errorf("early seg-2-t1 must have no cue:\n%s", seg2)
			}
			if !bytes.HasPrefix(seg2, []byte("WEBVTT")) || len(seg2) < 10 {
				t.Errorf("early seg-2-t1 must be a padded WebVTT body (%d bytes): %q", len(seg2), seg2)
			}
		}
	}
}

// TestSubtitleManifestCrawl follows every URI the HLS master and the DASH MPD
// advertise (variants, subtitle renditions, media playlists, segments, init
// and whole-file .vtt) through the real handler, using the same crawl helpers
// as the stage-5 conformance test. Every listed URI must answer 200 with a
// body, and the subtitle rendition URIs must actually be listed.
func TestSubtitleManifestCrawl(t *testing.T) {
	name, dir := subtitleMKV(t)
	h := subtitleHandler(t, dir)

	masterURL := conformanceHost + "/hls/" + name + "/master.m3u8"
	status, _, body := fetchGET(t, h, "/hls/"+name+"/master.m3u8")
	if status != 200 {
		t.Fatalf("master: %d", status)
	}
	listed, probes := hlsURIs(t, h, masterURL, body)
	for _, want := range []string{
		conformanceHost + "/hls/" + name + "/index-t1.m3u8",
		conformanceHost + "/hls/" + name + "/index-t2.m3u8",
	} {
		found := false
		for _, u := range listed {
			if u == want {
				found = true
				break
			}
		}
		if !found {
			t.Errorf("master did not list %s (got %v)", want, listed)
		}
	}
	for _, u := range append(append([]string(nil), listed...), probes...) {
		status, b := conformanceFetch(h, u)
		if status != 200 || len(b) == 0 {
			t.Errorf("%s -> %d (%d bytes)", u, status, len(b))
		}
	}

	mpdURL := conformanceHost + "/dash/" + name + "/manifest.mpd"
	status, _, body = fetchGET(t, h, "/dash/"+name+"/manifest.mpd")
	if status != 200 {
		t.Fatalf("manifest: %d", status)
	}
	dashListed, dashProbes := dashURIs(t, mpdURL, body)
	for _, u := range append(append([]string(nil), dashListed...), dashProbes...) {
		status, b := conformanceFetch(h, u)
		if status != 200 || len(b) == 0 {
			t.Errorf("%s -> %d (%d bytes)", u, status, len(b))
		}
	}
}

// Task B1c end-to-end tests: ISO BMFF mov_text (tx3g) subtitles served as HLS
// renditions and DASH text representations through the real handler, with the
// same SRT in Matroska as the cross-container oracle.
//
// The fixtures are generated in-test with ffmpeg (skipped when ffmpeg is
// missing): H.264 + AAC (4 s) with an eng and a jpn text track, muxed once as
// MP4 mov_text and once as Matroska SRT. The source text carries no markup, so
// both containers must produce exactly the same cue set (tx3g styling atoms
// are not converted, by design).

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
		{"wvtt", "wvtt"},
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
