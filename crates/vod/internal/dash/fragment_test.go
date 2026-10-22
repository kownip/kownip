// Tests for the DASH fragment adapter: earliest-presentation-time math
// against reference-observed values, and the single-track params mapping.
//
// Pure unit tests on hand-built tracks (the rescale pipeline is exercised in
// internal/mp4's tests); values below are the reference's served tfdt/sidx
// ept for avc_aac.mp4 / hevc_aac.mp4 (version 2 URLs).
package dash

import (
	"testing"

	"github.com/kownip/vod/internal/media"
)

func eptVideoTrack(firstOff uint64, firstPts, initial uint32, frames int) media.Track {
	fr := make([]media.Frame, frames)
	fr[0].PTSDelay = firstPts
	return media.Track{
		MediaInfo: media.MediaInfo{
			MediaType: media.MediaTypeVideo,
			Timescale: media.DASHTimescale,
			Video:     &media.VideoInfo{InitialPTSDelay: initial},
		},
		Frames:               fr,
		FirstFrameTimeOffset: firstOff,
	}
}

func TestEarliestPresentationTime(t *testing.T) {
	cases := []struct {
		name    string
		track   media.Track
		version uint32
		want    uint64
	}{
		{"avc seg0", eptVideoTrack(0, 0, 0, 120), 2, 0},
		{"avc seg1", eptVideoTrack(360000, 0, 0, 120), 2, 360000},
		{"hevc seg0", eptVideoTrack(0, 6000, 6000, 120), 2, 0},
		{"hevc seg1", eptVideoTrack(360000, 3000, 6000, 120), 2, 357000},
		{"audio seg1", func() media.Track {
			tr := eptVideoTrack(360960, 0, 0, 187)
			tr.MediaInfo.MediaType = media.MediaTypeAudio
			tr.MediaInfo.Video = nil
			tr.MediaInfo.Audio = &media.AudioInfo{}
			return tr
		}(), 2, 360960},
	}
	for _, c := range cases {
		if got := EarliestPresentationTime(0, 0, &c.track, c.version); got != c.want {
			t.Fatalf("%s: ept = %d, want %d", c.name, got, c.want)
		}
	}
}

func TestSingleTrackParams(t *testing.T) {
	tr := eptVideoTrack(360000, 3000, 6000, 120)
	tr.FirstFrameIndex = 120
	tr.FrameCount = 120
	tr.TotalFramesSize = 100000
	tr.TotalFramesDuration = 360000
	p := SingleTrackParams(1, 2, 0, 0, tr)
	if p.SegmentIndex != 1 || p.Version != 2 {
		t.Fatalf("index/version = %d/%d", p.SegmentIndex, p.Version)
	}
	if len(p.Tracks) != 1 || len(p.Tracks[0].Frames) != 120 {
		t.Fatalf("tracks = %d", len(p.Tracks))
	}
	if p.EarliestPresentationTime != 357000 {
		t.Fatalf("ept = %d, want 357000", p.EarliestPresentationTime)
	}
	// tfdt is the decode time of the window's first sample, not the
	// presentation time (G10: the reference wrote 357000 here, one frame
	// early, because it reused the sidx value for baseMediaDecodeTime).
	if got := p.Tracks[0].EarliestPresentationTime; got != 360000 {
		t.Fatalf("tfdt = %d, want 360000", got)
	}
	if p.InitialPTSDelay != 6000 {
		t.Fatalf("initial = %d, want 6000", p.InitialPTSDelay)
	}
	if p.SampleDescriptionIndex != 0 {
		t.Fatalf("sdi = %d", p.SampleDescriptionIndex)
	}
	if d := SidxDuration([]media.Track{tr}); d != 360000 {
		t.Fatalf("sidx duration = %d", d)
	}
}
