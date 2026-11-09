package vod

import (
	"errors"
	"testing"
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
