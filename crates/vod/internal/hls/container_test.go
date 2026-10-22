package hls

import (
	"testing"

	"github.com/kownip/vod/internal/media"
)

// TestSelectContainerFLACForcesFMP4 pins the A1 decision: with the AUTO
// container, a track the MPEG-TS muxer cannot carry (FLAC) selects fMP4 even
// when the first track is AVC video. Without this /hls/ advertises fLaC in the
// master while the .ts segments silently drop the audio (backlog G1).
func TestSelectContainerFLACForcesFMP4(t *testing.T) {
	avc := &Track{MediaType: media.MediaTypeVideo, CodecID: media.CodecAVC}
	hevc := &Track{MediaType: media.MediaTypeVideo, CodecID: media.CodecHEVC}
	aac := &Track{MediaType: media.MediaTypeAudio, CodecID: media.CodecAAC}
	flac := &Track{MediaType: media.MediaTypeAudio, CodecID: media.CodecFLAC}

	cases := []struct {
		name     string
		conf     ContainerFormat
		tracks   []*Track
		expected ContainerFormat
	}{
		{"avc+aac stays ts", ContainerAuto, []*Track{avc, aac}, ContainerMPEGTS},
		{"avc+flac becomes fmp4", ContainerAuto, []*Track{avc, flac}, ContainerFMP4},
		{"flac audio first becomes fmp4", ContainerAuto, []*Track{flac}, ContainerFMP4},
		{"hevc first is unchanged", ContainerAuto, []*Track{hevc, aac}, ContainerFMP4},
		{"explicit ts keeps flac on ts", ContainerMPEGTS, []*Track{avc, flac}, ContainerMPEGTS},
		{"explicit fmp4 is unchanged", ContainerFMP4, []*Track{avc, aac}, ContainerFMP4},
		{"subtitle-only stays ts", ContainerAuto, []*Track{
			{MediaType: media.MediaTypeSubtitle, CodecID: media.CodecWebVTT},
		}, ContainerMPEGTS},
		{"empty selects ts", ContainerAuto, nil, ContainerMPEGTS},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			got := SelectContainerForTracks(tc.conf, tc.tracks, EncNone)
			if got != tc.expected {
				t.Fatalf("SelectContainerForTracks = %v, want %v", got, tc.expected)
			}
		})
	}
}
