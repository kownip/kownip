package scan

import (
	"testing"

	"github.com/kownip/moss/internal/vodengine"
)

// Probe outputs as vod reports them: an HDR10 HEVC video, a Dolby Vision one,
// a TrueHD Atmos track and a plain stereo AAC track. The fixtures carry what
// the probe reports; Atmos and the Dolby Vision profile are not in it yet.
func TestTracksFromCarriesStreamDetails(t *testing.T) {
	info := &vodengine.MediaInfo{Tracks: []vodengine.Track{
		{Index: 0, Number: 1, Type: vodengine.TrackVideo, CodecName: "hevc", Default: true,
			Video: &vodengine.VideoInfo{Width: 3840, Height: 2160, HDR: "hdr10"}},
		{Index: 1, Number: 1, Type: vodengine.TrackVideo, CodecName: "hevc",
			Video: &vodengine.VideoInfo{Width: 3840, Height: 2160, HDR: "dolby_vision"}},
		{Index: 2, Number: 1, Type: vodengine.TrackAudio, CodecName: "truehd", Default: true,
			Audio: &vodengine.AudioInfo{Channels: 8, Layout: "7.1", SampleRate: 48000}},
		{Index: 3, Number: 1, Type: vodengine.TrackAudio, CodecName: "aac",
			Audio: &vodengine.AudioInfo{Channels: 2, Layout: "stereo", SampleRate: 48000}},
		{Index: 4, Number: 1, Type: vodengine.TrackVideo, CodecName: "h264",
			Video: &vodengine.VideoInfo{Width: 1920, Height: 1080}},
	}}

	got := tracksFrom(info)
	if len(got) != 5 {
		t.Fatalf("tracksFrom = %d tracks, want 5", len(got))
	}
	cases := []struct {
		name, hdr, profile string
	}{
		{"hdr10", "hdr10", ""},
		{"dolby vision", "dolby_vision", ""},
		{"truehd atmos", "", "truehd"},
		{"sdr aac", "", ""},
		{"sdr h264", "", ""},
	}
	for i, c := range cases {
		if got[i].HDRFormat != c.hdr || got[i].Profile != c.profile {
			t.Errorf("%s: hdr %q profile %q, want hdr %q profile %q", c.name, got[i].HDRFormat, got[i].Profile, c.hdr, c.profile)
		}
	}
	if got[2].Channels != 8 || got[2].Codec != "truehd" {
		t.Errorf("truehd track = %+v", got[2])
	}
}
