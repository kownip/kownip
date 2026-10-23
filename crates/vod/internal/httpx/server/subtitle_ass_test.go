package server

// Task B4a, part 3: sub-t<N>.ass serves an embedded ASS track as a complete .ass
// document under all three prefixes. The fixture is muxed by ffmpeg, and the
// events are compared with ffmpeg's own ASS output for the same track; the test
// skips when ffmpeg is missing.

import (
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/verr"
)

// assScript is the ASS track: a plain line with a comma in its text, a
// positioned line with an override block and a hard line break, and a line on
// another layer with its own style name.
const assScript = `[Script Info]
ScriptType: v4.00+
PlayResX: 320
PlayResY: 180

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,Arial,20,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,0,2,10,10,10,1
Style: Sign,Arial,28,&H0000FFFF,&H000000FF,&H00000000,&H00000000,1,0,0,0,100,100,0,0,1,2,0,8,10,10,10,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.00,0:00:00.80,Default,,0,0,0,,Hello, world
Dialogue: 0,0:00:00.90,0:00:01.80,Default,,0,0,0,,{\pos(100,50)\i1}Second\Nline
Dialogue: 1,0:00:01.90,0:00:02.60,Sign,Narrator,0,0,0,,Third {\fs30}event
`

// assSRT is the first subtitle track, so the ASS track is the second: the
// per-type number sub-t2.ass.
const assSRT = `1
00:00:00,000 --> 00:00:00.800
First line

2
00:00:01,000 --> 00:00:01,500
Another
`

// subsFixture adds subs.mkv to the attachment fixture directory: a short clip,
// an SRT track (subtitle 1) and the ASS track (subtitle 2).
func subsFixture(t *testing.T) string {
	t.Helper()
	dir, _ := attachmentFixture(t)
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	write := func(name, data string) string {
		path := filepath.Join(dir, name)
		if err := os.WriteFile(path, []byte(data), 0o644); err != nil {
			t.Fatal(err)
		}
		return path
	}
	srt := write("subs.srt", assSRT)
	ass := write("subs.ass", assScript)
	mux := []string{"-v", "error", "-y",
		"-f", "lavfi", "-i", "testsrc=size=160x90:rate=10:duration=3",
		"-i", srt, "-i", ass,
		"-map", "0:v", "-map", "1", "-map", "2",
		"-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p",
		"-c:s", "copy",
		filepath.Join(dir, "subs.mkv")}
	if out, err := exec.Command(ffmpeg, mux...).CombinedOutput(); err != nil {
		t.Skipf("ffmpeg cannot mux the subtitle fixture (%v): %s", err, out)
	}
	return dir
}

// ffmpegASS returns ffmpeg's own .ass rendering of subtitle stream s (0-based
// among subtitles) of the file in dir: the oracle for the served document.
func ffmpegASS(t *testing.T, dir string, s int) string {
	t.Helper()
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	out := filepath.Join(dir, "oracle.ass")
	args := []string{"-v", "error", "-y", "-i", filepath.Join(dir, "subs.mkv"),
		"-map", "0:s:" + strconv.Itoa(s), "-c:s", "ass", out}
	if msg, err := exec.Command(ffmpeg, args...).CombinedOutput(); err != nil {
		t.Fatalf("ffmpeg oracle: %v: %s", err, msg)
	}
	b, err := os.ReadFile(out)
	if err != nil {
		t.Fatal(err)
	}
	return string(b)
}

// assHeader is the document up to its first Dialogue line.
func assHeader(doc string) string {
	if i := strings.Index(doc, "\nDialogue:"); i >= 0 {
		return doc[:i+1]
	}
	return doc
}

// assEvents returns one key per Dialogue line: layer, start, end, style and
// text. The name, margins and effect are left out: they are not part of the
// oracle comparison.
func assEvents(doc string) []string {
	var out []string
	for _, line := range strings.Split(doc, "\n") {
		rest, ok := strings.CutPrefix(line, "Dialogue:")
		if !ok {
			continue
		}
		f := strings.SplitN(strings.TrimLeft(rest, " "), ",", 10)
		if len(f) != 10 {
			continue
		}
		out = append(out, strings.Join([]string{f[0], f[1], f[2], f[3], f[9]}, "|"))
	}
	return out
}

// TestSubtitleASSBody pins the 200 response under every prefix: the header and
// the events match ffmpeg's ASS output for the same track, the Content-Type is
// text/x-ssa, and the RequestEvent kind is subtitle_ass.
func TestSubtitleASSBody(t *testing.T) {
	dir := subsFixture(t)
	oracle := ffmpegASS(t, dir, 1)
	rig := newAttachmentRig(t, dir)
	for _, prefix := range attachmentPrefixes {
		rec := rig.serve(http.MethodGet, "/"+prefix+"/subs.mkv/sub-t2.ass", "")
		if rec.Code != http.StatusOK {
			t.Fatalf("%s: status %d: %s", prefix, rec.Code, rec.Body.String())
		}
		if got := rec.Header().Get("Content-Type"); got != "text/x-ssa" {
			t.Errorf("%s: Content-Type = %q, want text/x-ssa", prefix, got)
		}
		doc := rec.Body.String()
		if got, want := assHeader(doc), assHeader(oracle); got != want {
			t.Errorf("%s: header differs from ffmpeg's:\n got %q\nwant %q", prefix, got, want)
		}
		got, want := assEvents(doc), assEvents(oracle)
		if strings.Join(got, "\n") != strings.Join(want, "\n") {
			t.Errorf("%s: events differ from ffmpeg's:\n got %q\nwant %q", prefix, got, want)
		}
		if len(got) != 3 {
			t.Errorf("%s: %d events, want 3", prefix, len(got))
		}
	}

	// The override block and the hard break are text, not markup, so they
	// survive verbatim.
	rec := rig.serve(http.MethodGet, "/dash/subs.mkv/sub-t2.ass", "")
	if !strings.Contains(rec.Body.String(), `{\pos(100,50)\i1}Second\Nline`) {
		t.Errorf("override block or hard break lost:\n%s", rec.Body.String())
	}

	if n := len(rig.events); n != len(attachmentPrefixes)+1 {
		t.Fatalf("got %d events, want %d", n, len(attachmentPrefixes)+1)
	}
	for _, ev := range rig.events {
		if ev.Kind != "subtitle_ass" {
			t.Errorf("event kind %q, want subtitle_ass", ev.Kind)
		}
	}
}

// TestSubtitleASS404s: a track that is not ASS (the SRT track 1), a missing
// track, a track number that is not positive, a non-Matroska file and an MP4
// asset are all 404.
func TestSubtitleASS404s(t *testing.T) {
	dir := subsFixture(t)
	rig := newAttachmentRig(t, dir)
	for _, target := range []string{
		"/hls/subs.mkv/sub-t1.ass",
		"/dash/subs.mkv/sub-t3.ass",
		"/hls/subs.mkv/sub-t0.ass",
		"/hls/subs.mkv/sub-tx.ass",
		"/hls/plain.mp4/sub-t2.ass",
		"/dash/plain.mp4/sub-t1.ass",
		"/hls/junk.mkv/sub-t2.ass",
	} {
		if rec := rig.serve(http.MethodGet, target, ""); rec.Code != http.StatusNotFound {
			t.Errorf("%s: status %d, want 404 (%s)", target, rec.Code, rec.Body.String())
		}
	}
}

// TestSubtitleASSAuthorizer runs the Authorizer on the ASS route and honours its
// refusal: the status follows the error class and the document is never sent.
func TestSubtitleASSAuthorizer(t *testing.T) {
	dir := subsFixture(t)
	rig := newAttachmentRig(t, dir)

	rig.authErr = verr.ErrForbidden
	rec := rig.serve(http.MethodGet, "/dash/subs.mkv/sub-t2.ass", "")
	if rec.Code != http.StatusForbidden {
		t.Errorf("denied: status %d, want 403", rec.Code)
	}
	if strings.Contains(rec.Body.String(), "Dialogue:") {
		t.Error("denied: events leaked into the response")
	}
	if last := rig.events[len(rig.events)-1]; last.Status != http.StatusForbidden || last.Kind != "subtitle_ass" || last.Err == nil {
		t.Errorf("denied event = %+v, want status 403, Kind subtitle_ass, Err set", last)
	}

	rig.authErr = nil
	if rec := rig.serve(http.MethodGet, "/hls/subs.mkv/sub-t2.ass", ""); rec.Code != http.StatusOK {
		t.Errorf("allowed: status %d, want 200", rec.Code)
	}
}

// TestSubtitleASSNotInManifests: the ASS route is served beside the manifests,
// never listed in them.
func TestSubtitleASSNotInManifests(t *testing.T) {
	dir := subsFixture(t)
	rig := newAttachmentRig(t, dir)
	for _, target := range []string{
		"/hls/subs.mkv/master.m3u8",
		"/hls/subs.mkv/index-t2.m3u8",
		"/dash/subs.mkv/manifest.mpd",
	} {
		rec := rig.serve(http.MethodGet, target, "")
		if rec.Code != http.StatusOK {
			t.Fatalf("%s: status %d", target, rec.Code)
		}
		if strings.Contains(rec.Body.String(), ".ass") {
			t.Errorf("%s lists an .ass URL", target)
		}
	}
}
