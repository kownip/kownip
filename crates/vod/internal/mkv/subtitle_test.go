package mkv

// Task B1a: subtitle tracks in Matroska. The fixtures are generated with
// ffmpeg (skipped when it is missing or lacks the required encoders), so the
// tests run against real muxer output rather than hand-built EBML.

import (
	"bytes"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/media"
)

const subtitleSRT = `1
00:00:00,500 --> 00:00:02,000
Hello <i>world</i> & friends

2
00:00:02,500 --> 00:00:04,000
Second cue
`

const subtitleASS = `[Script Info]
ScriptType: v4.00+
PlayResX: 640
PlayResY: 360

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,Arial,16,&Hffffff,&Hffffff,&H0,&H0,0,0,0,0,100,100,0,0,1,1,0,2,10,10,10,0

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.50,0:00:02.00,Default,,0,0,0,,{\i1}Italic{\i0}\Nnext line
Dialogue: 0,0:00:02.50,0:00:04.00,Default,,0,0,0,,{\an8}Top
`

const subtitleVTT = `WEBVTT

00:00:00.600 --> 00:00:02.100
WebVTT cue one

00:00:02.600 --> 00:00:04.000
WebVTT cue two
`

// subtitleFixture builds an MKV with h264+aac plus two SRT tracks (eng,
// jpn forced), one ASS track and one WebVTT track, returning the file's bytes.
func subtitleFixture(t *testing.T) []byte {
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
	en := write("en.srt", subtitleSRT)
	jp := write("jp.srt", strings.Replace(subtitleSRT, `{\an8}`, "", -1))
	ass := write("a.ass", subtitleASS)
	vtt := write("w.vtt", subtitleVTT)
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
	data, err := os.ReadFile(out)
	if err != nil {
		t.Fatal(err)
	}
	return data
}

func parseSubtitleFixture(t *testing.T) ([]media.Track, []byte) {
	t.Helper()
	data := subtitleFixture(t)
	params := media.ParseParams{
		ClipTo:        media.UnboundedClipTo,
		MaxFrameCount: 1 << 20,
		MaxFramesSize: 1 << 60,
		ParseType:     media.ParseFlagFramesAll,
		CodecsMask:    ^uint64(0),
	}
	tracks, _, err := ParseAll(data, params)
	if err != nil {
		t.Fatalf("ParseAll: %v", err)
	}
	return tracks, data
}

func subtitleTracks(tracks []media.Track) []media.Track {
	var out []media.Track
	for _, tr := range tracks {
		if tr.MediaInfo.MediaType == media.MediaTypeSubtitle {
			out = append(out, tr)
		}
	}
	return out
}

func TestSubtitleTracksFromFFmpeg(t *testing.T) {
	tracks, data := parseSubtitleFixture(t)
	subs := subtitleTracks(tracks)
	if len(subs) != 4 {
		t.Fatalf("subtitle tracks = %d, want 4 (srt eng, srt jpn, ass, webvtt)", len(subs))
	}

	want := []struct {
		codec   media.CodecID
		lang    string
		title   string
		forced  bool
		def     bool
		starts  []uint32
		durs    []uint32
		payload string
	}{
		{media.CodecSRT, "eng", "", false, true, []uint32{500, 2500}, []uint32{1500, 1500}, "Hello"},
		{media.CodecSRT, "jpn", "", true, false, []uint32{500, 2500}, []uint32{1500, 1500}, "Hello"},
		{media.CodecASS, "eng", "Styled", false, false, []uint32{500, 2500}, []uint32{1500, 1500}, "Italic"},
		{media.CodecWebVTT, "eng", "Web", false, false, []uint32{600, 2600}, []uint32{1500, 1400}, "WebVTT cue"},
	}
	for i, w := range want {
		tr := subs[i]
		info := tr.MediaInfo
		if info.CodecID != w.codec {
			t.Errorf("track %d codec = %d, want %d", i, info.CodecID, w.codec)
		}
		if info.Tags.LangStr != w.lang {
			t.Errorf("track %d language = %q, want %q", i, info.Tags.LangStr, w.lang)
		}
		if info.Tags.Title != w.title {
			t.Errorf("track %d title = %q, want %q", i, info.Tags.Title, w.title)
		}
		if tr.Forced != w.forced {
			t.Errorf("track %d forced = %v, want %v", i, tr.Forced, w.forced)
		}
		if info.Tags.IsDefault != w.def {
			t.Errorf("track %d default = %v, want %v", i, info.Tags.IsDefault, w.def)
		}
		if tr.Index != uint32(i) {
			t.Errorf("track %d per-type index = %d, want %d", i, tr.Index, i)
		}
		if len(tr.Frames) != 0 || tr.FrameCount != 0 {
			t.Errorf("track %d has a frame/GOP table; subtitle blocks belong in SubtitleBlocks", i)
		}
		if len(tr.SubtitleBlocks) != len(w.starts) {
			t.Fatalf("track %d blocks = %d, want %d", i, len(tr.SubtitleBlocks), len(w.starts))
		}
		if tr.SubtitleTruncated {
			t.Errorf("track %d unexpectedly truncated", i)
		}
		for j, b := range tr.SubtitleBlocks {
			if b.StartMS != w.starts[j] || b.DurationMS != w.durs[j] {
				t.Errorf("track %d block %d = start %d dur %d, want %d/%d",
					i, j, b.StartMS, b.DurationMS, w.starts[j], w.durs[j])
			}
			if b.Offset+uint64(b.Size) > uint64(len(data)) {
				t.Fatalf("track %d block %d range %d+%d past EOF %d", i, j, b.Offset, b.Size, len(data))
			}
			payload := data[b.Offset : b.Offset+uint64(b.Size)]
			if j == 0 && !bytes.Contains(payload, []byte(w.payload)) {
				t.Errorf("track %d block %d payload = %q, want it to contain %q", i, j, payload, w.payload)
			}
		}
	}

	// The A/V tables must be independent of whether subtitle tracks were
	// selected for this parse.
	withSubs := append([]media.Track(nil), tracks...)
	params := media.ParseParams{
		ClipTo:        media.UnboundedClipTo,
		MaxFrameCount: 1 << 20,
		MaxFramesSize: 1 << 60,
		ParseType:     media.ParseFlagFramesAll,
		CodecsMask: ^uint64(0) &^ (media.CodecFlag(media.CodecSRT) |
			media.CodecFlag(media.CodecASS) | media.CodecFlag(media.CodecSSA) |
			media.CodecFlag(media.CodecWebVTT)),
	}
	noSubs, _, err := ParseAll(data, params)
	if err != nil {
		t.Fatalf("ParseAll without subtitles: %v", err)
	}
	if len(subtitleTracks(noSubs)) != 0 {
		t.Fatalf("subtitle codecs mask still produced %d subtitle tracks", len(subtitleTracks(noSubs)))
	}
	var avWith, avWithout []media.Track
	for _, tr := range withSubs {
		if tr.MediaInfo.MediaType != media.MediaTypeSubtitle {
			avWith = append(avWith, tr)
		}
	}
	for _, tr := range noSubs {
		if tr.MediaInfo.MediaType != media.MediaTypeSubtitle {
			avWithout = append(avWithout, tr)
		}
	}
	if !reflect.DeepEqual(avWith, avWithout) {
		t.Fatalf("A/V tables changed when subtitle tracks were parsed\nwith: %+v\nwithout: %+v", avWith, avWithout)
	}
}

// TestSubtitleCodecMapping covers every CodecID the task lists, including the
// image-based ones (whose fixture cannot be produced by ffmpeg's text
// encoders), plus the guard against a type/CodecID contradiction.
func TestSubtitleCodecMapping(t *testing.T) {
	raw := []rawTrack{
		{num: 1, typ: TrackTypeVideo, codecID: []byte("V_MPEG4/ISO/AVC"), codecPrivate: []byte{1, 2, 3, 4, 5}, defaultFlag: true, defaultDuration: 40000000, pixelWidth: 320, pixelHeight: 180},
		{num: 2, typ: TrackTypeAudio, codecID: []byte("A_AAC"), codecPrivate: []byte{0x12, 0x10}, defaultFlag: true, sampleRate: 48000, channels: 2},
		{num: 3, typ: TrackTypeSubtitle, codecID: []byte("S_TEXT/UTF8"), defaultFlag: true, language: []byte("eng")},
		{num: 4, typ: TrackTypeSubtitle, codecID: []byte("S_TEXT/ASS"), defaultFlag: true, forcedFlag: true, language: []byte("jpn"), name: []byte("Signs"), nameSet: true},
		{num: 5, typ: TrackTypeSubtitle, codecID: []byte("S_TEXT/SSA"), defaultFlag: true},
		{num: 6, typ: TrackTypeSubtitle, codecID: []byte("S_TEXT/WEBVTT"), defaultFlag: true},
		{num: 7, typ: TrackTypeSubtitle, codecID: []byte("S_HDMV/PGS"), defaultFlag: true},
		{num: 8, typ: TrackTypeSubtitle, codecID: []byte("S_VOBSUB"), defaultFlag: true},
		{num: 9, typ: TrackTypeSubtitle, codecID: []byte("S_DVBSUB"), defaultFlag: true},
		// Contradiction: a video track declaring a text subtitle CodecID.
		{num: 10, typ: TrackTypeVideo, codecID: []byte("S_TEXT/UTF8")},
	}
	params := media.ParseParams{CodecsMask: ^uint64(0)}
	tracks, err := buildTracks(raw, 1000, 12000, params, sourceTags{})
	if err != nil {
		t.Fatal(err)
	}
	want := []struct {
		codec  media.CodecID
		lang   string
		title  string
		forced bool
		def    bool
		index  uint32
	}{
		{media.CodecSRT, "eng", "", false, true, 0},
		{media.CodecASS, "jpn", "Signs", true, true, 1},
		{media.CodecSSA, "", "", false, true, 2},
		{media.CodecWebVTT, "", "", false, true, 3},
		{media.CodecPGS, "", "", false, true, 4},
		{media.CodecVobSub, "", "", false, true, 5},
		{media.CodecDVBSub, "", "", false, true, 6},
	}
	subs := subtitleTracks(tracks)
	if len(subs) != len(want) {
		for _, tr := range tracks {
			t.Logf("track %d: type %d codec %d", tr.MediaInfo.TrackID, tr.MediaInfo.MediaType, tr.MediaInfo.CodecID)
		}
		t.Fatalf("subtitle tracks = %d, want %d", len(subs), len(want))
	}
	for i, w := range want {
		info := subs[i].MediaInfo
		if info.CodecID != w.codec || info.Tags.LangStr != w.lang || info.Tags.Title != w.title ||
			subs[i].Forced != w.forced || info.Tags.IsDefault != w.def || subs[i].Index != w.index {
			t.Errorf("subtitle %d = codec %d lang %q title %q forced %v default %v index %d, want %+v",
				i, info.CodecID, info.Tags.LangStr, info.Tags.Title, subs[i].Forced, info.Tags.IsDefault, subs[i].Index, w)
		}
		if info.Format != 0 || info.Video != nil || info.Audio != nil {
			t.Errorf("subtitle %d carries A/V metadata: format %d video %v audio %v", i, info.Format, info.Video, info.Audio)
		}
	}
}
