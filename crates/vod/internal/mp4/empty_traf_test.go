// J2 regression: a muxed fragment must not carry a traf for a track that has
// no samples in the window. The tail segment of several corpus files has
// audio only; the muxer still wrote a tfhd+tfdt traf with no trun for video,
// and its tfdt was 0 (a 12 s backwards jump). hls.js's passthrough remuxer
// rejects such a fragment ("audio and video track sample timestamps do not
// overlap", "Duration parsed from mp4 should be greater than zero") and falls
// back to playlist timing, which sets timestampOffset to the fragment start
// and doubles the reported duration (hevc_aac.mp4: 24.021333 s for a 12.021 s
// file).
package mp4

import (
	"encoding/binary"
	"testing"

	"github.com/kownip/vod/internal/media"
)

func emptyTrafTracks(videoFrames, audioFrames []media.Frame) FragmentParams {
	video := media.MediaInfo{MediaType: media.MediaTypeVideo, Timescale: 90000, Video: &media.VideoInfo{}}
	audio := media.MediaInfo{MediaType: media.MediaTypeAudio, Timescale: 48000, Audio: &media.AudioInfo{}}
	return FragmentParams{
		SegmentIndex: 4,
		Version:      1,
		Tracks: []FragmentTrack{
			{Info: video, Frames: videoFrames, EarliestPresentationTime: 1080000},
			{Info: audio, Frames: audioFrames, EarliestPresentationTime: 1080960},
		},
	}
}

// TestMultiTrackSkipsEmptyTraf checks both directions: an empty video track
// (the corpus tail case) and an empty audio track (the reverse) emit one traf
// each, with the surviving trun's data_offset still pointing at the first
// mdat payload byte.
func TestMultiTrackSkipsEmptyTraf(t *testing.T) {
	audioFrame := media.Frame{Size: 16, Duration: 960}
	videoFrame := media.Frame{Size: 32, Duration: 3000, KeyFrame: 1}
	cases := []struct {
		name         string
		video, audio []media.Frame
		wantTrack    uint32
		wantSamples  uint32
		wantBytes    uint64
	}{
		{"video empty", nil, []media.Frame{audioFrame}, 2, 1, 16},
		{"audio empty", []media.Frame{videoFrame}, nil, 1, 1, 32},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			header, mdatSize, err := BuildFragmentHeader(emptyTrafTracks(c.video, c.audio))
			if err != nil {
				t.Fatal(err)
			}
			moofSize, trafs := parseMoof(t, header)
			if len(trafs) != 1 {
				t.Fatalf("%d trafs, want 1 (one per track with samples)", len(trafs))
			}
			tr := trafs[0]
			if tr.trackID != c.wantTrack {
				t.Fatalf("traf track_ID %d, want %d", tr.trackID, c.wantTrack)
			}
			if len(tr.runs) != 1 || tr.runs[0].count != c.wantSamples {
				t.Fatalf("traf runs %v, want one run of %d", tr.runs, c.wantSamples)
			}
			if want := uint32(moofSize + 8); tr.runs[0].offset != want {
				t.Fatalf("trun data_offset %d, want %d (moof %d + mdat header)",
					tr.runs[0].offset, want, moofSize)
			}
			if want := uint64(8) + c.wantBytes; mdatSize != want {
				t.Fatalf("mdat size %d, want %d", mdatSize, want)
			}
			// The mdat header follows the moof, so the first sample byte is
			// exactly where the sole trun points.
			if len(header) != int(moofSize)+8 {
				t.Fatalf("header %d bytes, want moof %d + mdat header 8", len(header), moofSize)
			}
			if got := string(header[len(header)-4:]); got != "mdat" {
				t.Fatalf("header tail %q, want mdat", got)
			}
			// Guard against a stale media-size field: mdatSize must match the
			// declared box size in the header.
			if declared := binary.BigEndian.Uint32(header[len(header)-8:]); uint64(declared) != mdatSize {
				t.Fatalf("declared mdat size %d, want %d", declared, mdatSize)
			}
		})
	}

	t.Run("both tracks have samples", func(t *testing.T) {
		header, _, err := BuildFragmentHeader(emptyTrafTracks(
			[]media.Frame{videoFrame}, []media.Frame{audioFrame}))
		if err != nil {
			t.Fatal(err)
		}
		_, trafs := parseMoof(t, header)
		if len(trafs) != 2 {
			t.Fatalf("%d trafs, want 2", len(trafs))
		}
	})
}
