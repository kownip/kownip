package codec

// Tests for the Probe-only helpers: TrackName (the ffprobe-style short name
// the DTO calls CodecName) and ChannelLayoutName (the layout string the DTO
// calls Layout). Neither is used by the serving path, so they are pure maps.

import (
	"testing"

	"github.com/kownip/vod/internal/media"
)

func TestTrackName(t *testing.T) {
	for _, tc := range []struct {
		name string
		id   media.CodecID
		want string
	}{
		{"AVC", media.CodecAVC, "h264"},
		{"HEVC", media.CodecHEVC, "hevc"},
		{"VP8", media.CodecVP8, "vp8"},
		{"VP9", media.CodecVP9, "vp9"},
		{"AV1", media.CodecAV1, "av1"},
		{"AAC", media.CodecAAC, "aac"},
		{"AC3", media.CodecAC3, "ac3"},
		{"EAC3", media.CodecEAC3, "eac3"},
		{"MP3", media.CodecMP3, "mp3"},
		{"DTS", media.CodecDTS, "dts"},
		{"Vorbis", media.CodecVorbis, "vorbis"},
		{"Opus", media.CodecOpus, "opus"},
		{"FLAC", media.CodecFLAC, "flac"},
		{"WebVTT", media.CodecWebVTT, "webvtt"},
		{"SRT", media.CodecSRT, "subrip"},
		{"ASS", media.CodecASS, "ass"},
		{"SSA", media.CodecSSA, "ass"},
		{"MovText", media.CodecMovText, "mov_text"},
		{"TTML", media.CodecTTML, "ttml"},
		{"CEA608", media.CodecCEA608, "cea608"},
		{"PGS", media.CodecPGS, "hdmv_pgs_subtitle"},
		{"VobSub", media.CodecVobSub, "dvd_subtitle"},
		{"DVBSub", media.CodecDVBSub, "dvb_subtitle"},
		{"Invalid", media.CodecInvalid, ""},
	} {
		if got := TrackName(tc.id); got != tc.want {
			t.Errorf("TrackName(%s) = %q, want %q", tc.name, got, tc.want)
		}
	}
}

func TestChannelLayoutName(t *testing.T) {
	for _, tc := range []struct {
		name   string
		layout uint64
		want   string
	}{
		{"mono", ChLayoutMono, "mono"},
		{"stereo", ChLayoutStereo, "stereo"},
		{"surround", ChLayoutSurround, "3.0"},
		{"2.1", ChLayout2_1, "2.1"},
		{"4.0", ChLayout4Point0, "4.0"},
		{"2.2", ChLayout2_2, "quad(side)"},
		{"5.0", ChLayout5Point0, "5.0"},
		{"5.0(back)", ChLayout5Point0Back, "5.0(back)"},
		{"5.1", ChLayout5Point1Back, "5.1"},
		{"7.1", ChLayout7Point1WideBack, "7.1"},
		{"unknown", 0, ""},
		{"one bit", ChFrontLeft, ""},
	} {
		if got := ChannelLayoutName(tc.layout); got != tc.want {
			t.Errorf("ChannelLayoutName(%s) = %q, want %q", tc.name, got, tc.want)
		}
	}
}
