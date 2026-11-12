package selection

import (
	"testing"

	"github.com/kownip/moss/internal/vodengine"
)

// probed is a track as vod's probe reports it: CodecName is the ffprobe-style
// short name and Codec the RFC 6381 string (see vod internal/codec.TrackName and
// CodecName).
type probed struct{ name, full string }

var (
	pAVC    = probed{"h264", "avc1.640028"}
	pHEVC   = probed{"hevc", "hvc1.2.4.L153.90"}
	pAV1    = probed{"av1", "av01.0.08M.10"}
	pVP9    = probed{"vp9", "vp9"}
	pAAC    = probed{"aac", "mp4a.40.2"}
	pAC3    = probed{"ac3", "ac-3"}
	pEAC3   = probed{"eac3", "ec-3"}
	pMP3    = probed{"mp3", "mp4a.6b"}
	pDTS    = probed{"dts", "dtsc"}
	pFLAC   = probed{"flac", "fLaC"}
	pOpus   = probed{"opus", "opus"}
	pVorbis = probed{"vorbis", "vorbis"}
)

// A profile lists codecs by moss's short name (kow does) or by the names a
// browser or player knows them by. Each spelling a real client sends for a
// codec must admit that codec; a spelling of another codec must not.
func TestCodecAllowedSpellings(t *testing.T) {
	cases := []struct {
		track  probed
		accept []string
		reject []string
	}{
		{pAVC, []string{"h264", "H264", "avc", "avc1", "avc3", "avc1.640028"}, []string{"hevc", "av1"}},
		{pHEVC, []string{"hevc", "h265", "H.265", "hvc1", "hev1", "hvc1.2.4.L153.90"}, []string{"h264", "av1"}},
		{pAV1, []string{"av1", "av01", "av01.0.08M.10"}, []string{"vp9", "hevc"}},
		{pVP9, []string{"vp9", "vp09", "vp09.00.10.08", "vp09.02.10.10"}, []string{"vp8", "av1"}},
		{pAAC, []string{"aac", "mp4a.40.2", "mp4a.40", "mp4a"}, []string{"mp3", "ac3"}},
		{pAC3, []string{"ac3", "ac-3", "AC-3"}, []string{"eac3", "ec-3"}},
		{pEAC3, []string{"eac3", "ec-3", "ec3", "e-ac-3"}, []string{"ac3", "ac-3"}},
		{pMP3, []string{"mp3", "mp4a.6B", "mp4a.6b", "mp4a.69"}, []string{"aac", "mp4a.40.2"}},
		{pDTS, []string{"dts", "dtsc", "dtse", "dtsh", "dtsl", "dca"}, []string{"ac3", "truehd"}},
		{pFLAC, []string{"flac", "fLaC", "FLAC"}, []string{"opus", "alac"}},
		{pOpus, []string{"opus", "Opus"}, []string{"vorbis", "flac"}},
		{pVorbis, []string{"vorbis", "Vorbis"}, []string{"opus"}},
	}
	for _, c := range cases {
		tr := &vodengine.Track{CodecName: c.track.name, Codec: c.track.full}
		for _, s := range c.accept {
			if !codecAllowed(tr, []string{s}) {
				t.Errorf("%s (%s): profile %q should admit it", c.track.name, c.track.full, s)
			}
		}
		for _, s := range c.reject {
			if codecAllowed(tr, []string{s}) {
				t.Errorf("%s (%s): profile %q should not admit it", c.track.name, c.track.full, s)
			}
		}
	}
}

// A specific profile or level string is a limit, not a family name: a client
// that lists one H.264 or HEVC level is not taken to play every other level.
func TestCodecAllowedKeepsProfileLimits(t *testing.T) {
	hevc := &vodengine.Track{CodecName: "hevc", Codec: "hvc1.2.4.L153.90"}
	if codecAllowed(hevc, []string{"hvc1.1.6.L93.B0"}) {
		t.Error("an HEVC level 3.1 profile string admitted a level 5.1 HDR stream")
	}
	avc := &vodengine.Track{CodecName: "h264", Codec: "avc1.640028"}
	if codecAllowed(avc, []string{"avc1.42e01e"}) {
		t.Error("an avc1 baseline profile string admitted a high-profile stream")
	}
	if codecAllowed(avc, nil) != true {
		t.Error("an empty list should filter nothing")
	}
}

// The audio-only conversion is offered to a client that lists AAC under any of
// its spellings, and not to one that lists only another AAC profile.
func TestCodecListAllowsAACSpellings(t *testing.T) {
	for _, s := range []string{"aac", "AAC", "mp4a", "mp4a.40", "mp4a.40.2"} {
		if !codecListAllows([]string{s}, audioOnlyCodec, "mp4a.40.2") {
			t.Errorf("profile %q should admit AAC", s)
		}
	}
	for _, s := range []string{"mp4a.40.5", "mp3", "mp4a.69", "opus"} {
		if codecListAllows([]string{s}, audioOnlyCodec, "mp4a.40.2") {
			t.Errorf("profile %q should not admit AAC", s)
		}
	}
}
