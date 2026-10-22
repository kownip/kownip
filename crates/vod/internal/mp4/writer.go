// Package mp4 — writer side. Port of vod/mp4/{mp4_init_segment,mp4_fragment,mp4_muxer}.c
// (the reader is reader.go/frames.go/tracks.go/stsd.go/atoms.go).
//
// STATUS: interface frozen by W0.5; bodies are implemented by workstream T4.
// T8 (HTTP/router) compiles against these signatures, so they must not change
// without a plan amendment.
package mp4

import (
	"errors"

	"github.com/kownip/vod/internal/media"
)

// ErrWriterUnimplemented marks the T4 stubs.
var ErrWriterUnimplemented = errors.New("mp4: writer not implemented yet")

// InitSegmentParams ports the inputs of mp4_init_segment_build
// (vod/mp4/mp4_init_segment.c:mp4_init_segment_build).
type InitSegmentParams struct {
	// Tracks are the filtered tracks for THIS request (one file, already
	// filtered), in the reference's track order.
	Tracks []media.Track
	// Version is media_set->version: >= 2 selects the msix/iso5 ftyp and the
	// 64-bit mvhd/tkhd/mdhd variants when durations overflow (CONTEXT.md 5.2).
	Version uint32
	// DurationMillis is the presentation duration (mvhd/mdhd duration is
	// rescale(total_duration_ms, timescale), NOT 90000).
	DurationMillis uint64
	// Mode distinguishes the three init-segment flavours the reference emits
	// from the same builder: DASH (brand iso5/msix, trex per track), HLS-fMP4
	// (isom/avc1, the single-stream path) and the multi-track muxer variant.
	Mode InitSegmentMode
}

// InitSegmentMode selects the ftyp brand set and isolation rules.
type InitSegmentMode uint32

const (
	// InitModeDASH is dash_packager_build_init_mp4: "isom"/1/"isom","avc1",
	// or "iso5"/"iso5","dash","msix" for Version >= 2.
	InitModeDASH InitSegmentMode = iota
	// InitModeHLSFMP4 is the HLS EXT-X-MAP init segment (HLS_TIMESCALE 90000).
	InitModeHLSFMP4
	// InitModeMultiTrack is mp4_muxer_init_fragment's init segment.
	InitModeMultiTrack
)

// BuildInitSegment is implemented in init_segment.go; WriteFragment and
// BuildFragmentHeader in fragment.go. The signatures below are frozen by
// W0.5 (PLAN.md section 14): T8 compiles against them, so they must not
// change without a plan amendment.

// FragmentTrack is one track's contribution to a fragment.
type FragmentTrack struct {
	Info media.MediaInfo
	// Frames is the track's frame slice for this segment, in decode order.
	Frames []media.Frame
	// FirstFrameIndex / TotalFrameCount / TotalFrameSize / TotalFramesDuration
	// mirror the reference's per-sequence counters, which the trun and sidx
	// sizes are computed from analytically (no back-patching).
	FirstFrameIndex     uint32
	TotalFrameCount     uint32
	TotalFrameSize      uint64
	TotalFramesDuration uint64

	// EarliestPresentationTime is THIS track's tfdt: the DECODE time
	// (baseMediaDecodeTime) of its first sample in the fragment, i.e. the
	// fragment window's first DTS. It is NOT a presentation time and must
	// not be adjusted by the first sample's composition offset; the trun
	// writer already rebases those offsets by InitialPTSDelay. The C writes
	// one tfdt per traf with the track's own value
	// (mp4_fragment_write_tfdt_atom, called per traf), and the tracks can
	// differ by their A/V start skew (e.g. video 360000 vs audio 360960).
	// Zero is correct for a track with no samples in the fragment, which is
	// what the reference emits.
	EarliestPresentationTime uint64
}

// FragmentParams ports the inputs of dash_packager_build_fragment_header
// (vod/dash/dash_packager.c) plus the interleaving behaviour of
// mp4_muxer_init_fragment for the multi-track case.
type FragmentParams struct {
	SegmentIndex uint32
	Version      uint32
	// Tracks: one entry per track in the fragment. len(Tracks) == 1 is the
	// single-stream path (one traf); len(Tracks) > 1 emits one traf per track
	// and splits each track's samples into interleaved trun runs, which is what
	// the reference actually produces (14 truns per track for a 4s segment).
	Tracks []FragmentTrack
	// SampleDescriptionIndex is the tfhd sample_description_index (0 for the
	// single-stream path, which then omits the flag).
	SampleDescriptionIndex uint32
	// EarliestPresentationTime is the SIDX earliest_presentation_time only -
	// each traf's tfdt comes from FragmentTrack.EarliestPresentationTime. The C
	// takes the sidx value from the first clip/track that actually HAS frames
	// (CONTEXT.md 5.1), so a manifest wiring must not derive it from a track
	// that is empty in this segment.
	EarliestPresentationTime uint64
	// InitialPTSDelay is subtracted from each frame's pts_delay so trun v1
	// composition offsets are relative (PARSE_FLAG_INITIAL_PTS_DELAY).
	InitialPTSDelay uint32
}

// BuildFragmentHeader is implemented in fragment.go (single-track DASH path
// and multi-track muxer path).

// SampleReader supplies a frame's bytes. The HTTP layer wires this to the frame
// source / read cache; tests can back it with a file.
type SampleReader interface {
	// ReadFrame returns the full payload of f (no padding required).
	ReadFrame(f *media.Frame) ([]byte, error)
}

// WriteFragment is implemented in fragment.go: header first, then each
// track's sample bytes via SampleReader, streamed (no full-fragment
// buffering) so Content-Length comes from the analytic sizes.
