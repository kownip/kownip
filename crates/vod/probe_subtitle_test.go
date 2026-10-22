package vod

// Task B1a: Probe must list embedded Matroska subtitle tracks with their
// format, language, title, default and forced flags. The fixture is generated
// with ffmpeg; the corpus goldens (which have no embedded subtitle tracks) stay
// untouched.

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/source"
)

const probeSRT = `1
00:00:00,500 --> 00:00:02,000
Hello

2
00:00:02,500 --> 00:00:04,000
Second cue
`

const probeASS = `[Script Info]
ScriptType: v4.00+
PlayResX: 640
PlayResY: 360

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,Arial,16,&Hffffff,&Hffffff,&H0,&H0,0,0,0,0,100,100,0,0,1,1,0,2,10,10,10,0

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.50,0:00:02.00,Default,,0,0,0,,{\i1}Italic{\i0}
Dialogue: 0,0:00:02.50,0:00:04.00,Default,,0,0,0,,Second
`

const probeVTT = `WEBVTT

00:00:00.600 --> 00:00:02.100
WebVTT cue one

00:00:02.600 --> 00:00:04.000
WebVTT cue two
`

func probeSubtitleFixtureDir(t *testing.T) string {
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
	en := write("en.srt", probeSRT)
	jp := write("jp.srt", strings.Replace(probeSRT, "Hello", "Konnichiwa", 1))
	ass := write("a.ass", probeASS)
	vtt := write("w.vtt", probeVTT)
	out := filepath.Join(dir, "subs.mkv")
	cmd := exec.Command(ffmpeg, "-v", "error", "-y",
		"-f", "lavfi", "-i", "testsrc=size=320x180:rate=25:duration=4",
		"-f", "lavfi", "-i", "sine=frequency=440:duration=4",
		"-i", en, "-i", jp, "-i", ass, "-i", vtt,
		"-map", "0:v", "-map", "1:a", "-map", "2:s", "-map", "3:s", "-map", "4:s", "-map", "5:s",
		"-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac",
		"-c:s:0", "srt", "-c:s:1", "srt", "-c:s:2", "ass", "-c:s:3", "webvtt",
		"-metadata:s:s:0", "language=eng",
		"-metadata:s:s:1", "language=jpn",
		"-disposition:s:1", "forced",
		"-metadata:s:s:2", "language=eng", "-metadata:s:s:2", "title=Styled",
		"-metadata:s:s:3", "language=eng", "-metadata:s:s:3", "title=Web",
		"-disposition:s:0", "default",
		out)
	if output, err := cmd.CombinedOutput(); err != nil {
		t.Skipf("ffmpeg cannot mux the subtitle fixture (%v): %s", err, output)
	}
	return dir
}

func TestProbeEmbeddedSubtitles(t *testing.T) {
	dir := probeSubtitleFixtureDir(t)
	e := probeNewEngine(t, source.DirSource{Root: dir})
	asset, version, err := e.ProbeAsset(context.Background(), "subs.mkv")
	if err != nil {
		t.Fatalf("ProbeAsset: %v", err)
	}
	info := mediaInfoFromAsset(asset, version)
	if got, want := len(info.Tracks), 6; got != want {
		t.Fatalf("tracks = %d, want %d", got, want)
	}

	type want struct {
		format      string
		codecName   string
		lang        string
		title       string
		forced, def bool
		number      int
	}
	wants := []want{
		{"srt", "subrip", "eng", "", false, true, 1},
		{"srt", "subrip", "jpn", "", true, false, 2},
		{"ass", "ass", "eng", "Styled", false, false, 3},
		{"webvtt", "webvtt", "eng", "Web", false, false, 4},
	}
	for i, w := range wants {
		got := info.Tracks[2+i]
		if got.Type != TrackSubtitle {
			t.Errorf("track %d type = %q, want subtitle", i, got.Type)
		}
		if got.SubtitleFormat != w.format {
			t.Errorf("track %d subtitle_format = %q, want %q", i, got.SubtitleFormat, w.format)
		}
		if got.CodecName != w.codecName {
			t.Errorf("track %d codec_name = %q, want %q", i, got.CodecName, w.codecName)
		}
		if got.Codec != "" {
			t.Errorf("track %d codec = %q, want empty for subtitles", i, got.Codec)
		}
		if got.Language != w.lang {
			t.Errorf("track %d language = %q, want %q", i, got.Language, w.lang)
		}
		if got.Title != w.title {
			t.Errorf("track %d title = %q, want %q", i, got.Title, w.title)
		}
		if got.Forced != w.forced || got.Default != w.def {
			t.Errorf("track %d forced/default = %v/%v, want %v/%v", i, got.Forced, got.Default, w.forced, w.def)
		}
		if got.Number != w.number {
			t.Errorf("track %d number = %d, want %d", i, got.Number, w.number)
		}
		if got.Video != nil || got.Audio != nil {
			t.Errorf("track %d carries A/V info: %+v/%+v", i, got.Video, got.Audio)
		}
	}
}

// TestProbeSubtitleFormatMapping pins every subtitle codec's DTO format,
// including the image-based ones (which ffmpeg cannot generate from text).
func TestProbeSubtitleFormatMapping(t *testing.T) {
	for _, tc := range []struct {
		codec media.CodecID
		want  string
	}{
		{media.CodecWebVTT, "webvtt"},
		{media.CodecSRT, "srt"},
		{media.CodecASS, "ass"},
		{media.CodecSSA, "ssa"},
		{media.CodecMovText, "mov_text"},
		{media.CodecTTML, "ttml"},
		{media.CodecCEA608, "cea608"},
		{media.CodecPGS, "pgs"},
		{media.CodecVobSub, "vobsub"},
		{media.CodecDVBSub, "dvb"},
		{media.CodecAAC, ""},
	} {
		if got := probeSubtitleFormat(tc.codec); got != tc.want {
			t.Errorf("probeSubtitleFormat(%d) = %q, want %q", tc.codec, got, tc.want)
		}
	}
}

func TestProbeMP4WebVTTIsNotServable(t *testing.T) {
	tr := &media.Track{MediaInfo: media.MediaInfo{MediaType: media.MediaTypeSubtitle, CodecID: media.CodecWebVTT}}
	if got := probeTrack(0, media.FormatIDMP4, tr).SubtitleFormat; got != "wvtt" {
		t.Errorf("MP4 wvtt format = %q, want wvtt (unserved)", got)
	}
	if got := probeTrack(0, media.FormatIDMKV, tr).SubtitleFormat; got != "webvtt" {
		t.Errorf("MKV webvtt format = %q, want webvtt", got)
	}
	info := &MediaInfo{Tracks: []Track{
		{Index: 0, Number: 1, Type: TrackVideo, CodecName: "h264"},
		{Index: 1, Number: 1, Type: TrackSubtitle, SubtitleFormat: "wvtt"},
	}}
	v, err := CanServe(info, Target{Protocol: ProtocolHLS, Packager: PackagerFMP4})
	if err != nil {
		t.Fatal(err)
	}
	if v.Tracks[1].Served || v.Tracks[1].Reason != ReasonCodecUnsupportedForTarget {
		t.Errorf("MP4 wvtt verdict = %+v, want unserved codec_unsupported_for_target", v.Tracks[1])
	}
}
