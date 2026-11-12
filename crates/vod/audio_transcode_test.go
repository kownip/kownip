package vod

import (
	"errors"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/transcode/ffargs"
)

// dtsFile: h264 video, a default DTS audio track (1), a TrueHD track (2), an
// SRT subtitle (1) and a PGS subtitle (2).
func dtsFile() *MediaInfo {
	return &MediaInfo{Container: "matroska", Tracks: []Track{
		{Index: 0, Number: 1, Type: TrackVideo, CodecName: "h264", Default: true, Video: &VideoInfo{Width: 1920, Height: 1080}},
		{Index: 1, Number: 1, Type: TrackAudio, CodecName: "dts", Default: true},
		{Index: 2, Number: 2, Type: TrackAudio, CodecName: "truehd"},
		{Index: 3, Number: 1, Type: TrackSubtitle, CodecName: "subrip", SubtitleFormat: "srt"},
		{Index: 4, Number: 2, Type: TrackSubtitle, CodecName: "hdmv_pgs_subtitle", SubtitleFormat: "pgs"},
	}}
}

func audioTarget(audio, subtitle int) Target {
	return Target{
		Protocol: ProtocolHLS, Packager: PackagerFMP4, Video: 1, Audio: audio, Subtitle: subtitle,
		AudioTranscode: &AudioTranscodeSpec{Codec: "aac", Channels: 6, BitrateBPS: 384_000},
	}
}

// TestCanServeAudioTranscode: the DTS the browser cannot play is converted, and
// the h264 video and the text subtitle stay on the remux path.
func TestCanServeAudioTranscode(t *testing.T) {
	info := dtsFile()

	// Without AudioTranscode the same file is refused: DTS is not in the hls+fmp4 remux table.
	plain := audioTarget(1, 0)
	plain.AudioTranscode = nil
	pv, err := CanServe(info, plain)
	if err != nil {
		t.Fatalf("CanServe plain: %v", err)
	}
	if pv.OK {
		t.Fatalf("plain hls+fmp4 with DTS = OK, want refused: %+v", pv.Tracks)
	}

	v, err := CanServe(info, audioTarget(1, 1))
	if err != nil {
		t.Fatalf("CanServe: %v", err)
	}
	if !v.OK || v.Mode != ModeTranscode {
		t.Fatalf("OK = %v, Mode = %q; want OK true, Mode transcode: %+v", v.OK, v.Mode, v.Tracks)
	}
	want := []TrackVerdict{
		{Index: 0, Served: true, Mode: ModeRemux},
		{Index: 1, Served: true, Mode: ModeTranscode},
		{Index: 2, Served: false, Reason: ReasonNotSelected},
		{Index: 3, Served: true, Mode: ModeRemux},
		{Index: 4, Served: false, Reason: ReasonSubtitleImageBased},
	}
	for i, w := range want {
		if v.Tracks[i] != w {
			t.Errorf("track %d = %+v, want %+v", i, v.Tracks[i], w)
		}
	}

	// The target names its tracks: audio 0 (the default) is an input error.
	if _, err := CanServe(info, audioTarget(0, 0)); err == nil {
		t.Error("audio 0: error = nil, want an input error")
	}

	// The second audio track can be chosen instead.
	second, err := CanServe(info, audioTarget(2, 0))
	if err != nil || !second.OK || second.Tracks[2].Mode != ModeTranscode || second.Tracks[1].Reason != ReasonNotSelected {
		t.Errorf("audio 2: err = %v, verdict = %+v", err, second)
	}

	// An image subtitle named by the target still refuses: it needs burn-in.
	if bad, err := CanServe(info, audioTarget(1, 2)); err != nil || bad.OK {
		t.Errorf("PGS selected: err = %v, OK = %v; want refused", err, bad.OK)
	}
}

func TestCanServeAudioTranscodeRefusals(t *testing.T) {
	info := dtsFile()

	// A video the remux path cannot carry still fails the target.
	bad := dtsFile()
	bad.Tracks[0].CodecName = "mpeg4"
	if v, err := CanServe(bad, audioTarget(1, 0)); err != nil || v.OK {
		t.Errorf("mpeg4 video: err = %v, OK = %v; want refused", err, v.OK)
	}

	// An audio codec ffmpeg is not expected to decode.
	odd := dtsFile()
	odd.Tracks[1].CodecName = "wmapro"
	v, err := CanServe(odd, audioTarget(1, 0))
	if err != nil || v.OK || v.Tracks[1].Reason != ReasonCodecUnsupportedForTarget {
		t.Errorf("wmapro: err = %v, verdict = %+v", err, v)
	}

	// No ffmpeg: the audio is refused as transcode_unavailable, the rest unchanged.
	off := &Engine{}
	v, err = off.CanServe(info, audioTarget(1, 0))
	if err != nil || v.OK || v.Tracks[1].Reason != ReasonTranscodeUnavailable || v.Tracks[0].Mode != ModeRemux {
		t.Errorf("engine without ffmpeg: err = %v, verdict = %+v", err, v)
	}

	// Input errors come first.
	for name, tg := range map[string]Target{
		"dash":     func() Target { t := audioTarget(1, 0); t.Protocol, t.Packager = ProtocolDASH, PackagerFMP4; return t }(),
		"mpegts":   func() Target { t := audioTarget(1, 0); t.Packager = PackagerMPEGTS; return t }(),
		"bad spec": func() Target { t := audioTarget(1, 0); t.AudioTranscode.Channels = 9; return t }(),
		"both":     func() Target { t := audioTarget(1, 0); t.Transcode = &TranscodeSpec{VideoCodec: "h264"}; return t }(),
		"no audio": func() Target { t := audioTarget(1, 0); return t }(),
	} {
		in := info
		if name == "no audio" {
			in = &MediaInfo{Container: "matroska", Tracks: []Track{info.Tracks[0]}}
		}
		if _, err := CanServe(in, tg); err == nil {
			t.Errorf("%s: error = nil, want an input error", name)
		}
	}
	if _, err := CanServe(info, func() Target { t := audioTarget(1, 0); t.Packager = PackagerMPEGTS; return t }()); !errors.Is(err, ErrUnsupportedFormat) {
		t.Errorf("hls+mpegts error = %v, want ErrUnsupportedFormat", err)
	}
}

func TestLocationAudioTranscode(t *testing.T) {
	got, err := Location("f1", audioTarget(2, 1))
	if err != nil {
		t.Fatalf("Location: %v", err)
	}
	if want := "hlsfmp4/f1/master-v1-a2-t1-qaac6r384.m3u8"; got != want {
		t.Errorf("Location = %q, want %q", got, want)
	}
	if _, err := Location("f1", func() Target { t := audioTarget(1, 0); t.Packager = PackagerMPEGTS; return t }()); !errors.Is(err, ErrUnsupportedFormat) {
		t.Errorf("hls+mpegts error = %v, want ErrUnsupportedFormat", err)
	}
	both := audioTarget(1, 0)
	both.Transcode = &TranscodeSpec{VideoCodec: "h264"}
	if _, err := Location("f1", both); err == nil {
		t.Error("Transcode and AudioTranscode together: error = nil")
	}
}

// eac3File is the triggering file of backlog B7's E-AC-3 follow-up: 4K HEVC with
// an E-AC-3 5.1 track, which a Chromium player cannot decode.
func eac3File() *MediaInfo {
	return &MediaInfo{Container: "matroska", Tracks: []Track{
		{Index: 0, Number: 1, Type: TrackVideo, CodecName: "hevc", Default: true, Video: &VideoInfo{Width: 3840, Height: 2160}},
		{Index: 1, Number: 1, Type: TrackAudio, CodecName: "eac3", Default: true, Audio: &AudioInfo{Channels: 6}},
	}}
}

// TestCanServeAudioTranscodeEAC3: an E-AC-3 source is converted to AAC while the
// HEVC stays on the remux path; the same file without AudioTranscode is a plain
// remux verdict that does not mention the converted audio.
func TestCanServeAudioTranscodeEAC3(t *testing.T) {
	v, err := CanServe(eac3File(), audioTarget(1, 0))
	if err != nil {
		t.Fatal(err)
	}
	if !v.OK || v.Mode != ModeTranscode {
		t.Fatalf("OK = %v, Mode = %q; want OK true, Mode transcode: %+v", v.OK, v.Mode, v.Tracks)
	}
	want := []TrackVerdict{{Index: 0, Served: true, Mode: ModeRemux}, {Index: 1, Served: true, Mode: ModeTranscode}}
	for i, w := range want {
		if v.Tracks[i] != w {
			t.Errorf("track %d = %+v, want %+v", i, v.Tracks[i], w)
		}
	}
}

// fakeFFmpegInfo is a Detect result with exactly the named components.
func fakeFFmpegInfo(decoders, encoders []string) *ffargs.Info {
	set := func(names []string) map[string]bool {
		m := map[string]bool{}
		for _, n := range names {
			m[n] = true
		}
		return m
	}
	return &ffargs.Info{Decoders: set(decoders), Encoders: set(encoders)}
}

// TestCanServeAudioTranscodeFFmpegComponents: an ffmpeg without the E-AC-3
// decoder or the AAC encoder refuses the conversion as transcode_unavailable,
// with the video still reported as a remux. The refusal is the verdict, not an
// error, and OK is false so a caller cannot fall through to an E-AC-3 remux.
func TestCanServeAudioTranscodeFFmpegComponents(t *testing.T) {
	for name, tc := range map[string]struct {
		ff     *ffargs.Info
		wantOK bool
	}{
		"complete":       {fakeFFmpegInfo([]string{"eac3"}, []string{"aac"}), true},
		"no eac3 decode": {fakeFFmpegInfo([]string{"ac3", "aac"}, []string{"aac"}), false},
		"no aac encode":  {fakeFFmpegInfo([]string{"eac3"}, []string{"libx264"}), false},
	} {
		t.Run(name, func(t *testing.T) {
			v, err := canServe(eac3File(), audioTarget(1, 0), true, false, tc.ff)
			if err != nil {
				t.Fatal(err)
			}
			if v.OK != tc.wantOK {
				t.Fatalf("OK = %v, want %v: %+v", v.OK, tc.wantOK, v.Tracks)
			}
			if tc.wantOK {
				return
			}
			if v.Tracks[1].Served || v.Tracks[1].Reason != ReasonTranscodeUnavailable || v.Tracks[0].Mode != ModeRemux {
				t.Errorf("tracks = %+v, want audio refused as transcode_unavailable, video remux", v.Tracks)
			}
		})
	}

	// An eac3 output needs the eac3 encoder.
	tg := audioTarget(1, 0)
	tg.AudioTranscode.Codec = "eac3"
	if v, _ := canServe(eac3File(), tg, true, false, fakeFFmpegInfo([]string{"eac3"}, []string{"aac"})); v.OK {
		t.Error("eac3 output without the eac3 encoder: OK = true, want refused")
	}
	// DTS is "dca" to ffmpeg.
	if v, _ := canServe(dtsFile(), audioTarget(1, 0), true, false, fakeFFmpegInfo([]string{"dca"}, []string{"aac"})); !v.OK {
		t.Error("dts with the dca decoder: OK = false, want served")
	}
}

func TestAudioInputCodecs(t *testing.T) {
	info := ffargs.Info{Decoders: map[string]bool{"eac3": true, "dca": true, "aac": true}}
	got := strings.Join(audioInputCodecs(info), ",")
	if got != "aac,dts,eac3" {
		t.Errorf("audioInputCodecs = %s, want aac,dts,eac3", got)
	}
}
