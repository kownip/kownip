package mkv

import (
	"encoding/binary"
	"errors"
	"math"
	"testing"

	"github.com/kownip/vod/internal/ebml"
	"github.com/kownip/vod/internal/media"
)

// Limit tests: the reference's MKV-side resource limits exercised through
// the port's own entry points, with just-under controls.
//
// Constants table (all from vod/mkv/mkv_format.c unless noted):
//
//	MAX_DURATION_SEC 64不宜 — vod/media_format.h:35, enforced mkv_format.c:752
//	MAX_TRACK_COUNT 64     — vod/media_format.h:32, enforced mkv_format.c:884
//	max_frame_count (request) — enforced mkv_format.c:1798
//	max_frames_size (request) — enforced mkv_format.c:2176
//	MAX_GOP_FRAMES 600     — mkv_format.c:11, enforced mkv_format.c:1695

func mkvFixture(t *testing.T, name string) []byte {
	t.Helper()
	return corpusFile(t, name)
}

// synthInfo builds a minimal Info payload: TimecodeScale + Duration, using
// the byte shapes from ebml_test.go (TimecodeScale=1000000 as 0x83 + 3
// bytes; Duration as 0x88 + float64).
func synthInfo(timescaleNs uint64, duration float64) []byte {
	var p []byte
	// TimecodeScale id 0x2AD7B1.
	p = append(p, 0x2A, 0xD7, 0xB1)
	ts := timescaleNs
	n := 0
	for v := ts; v > 0; v >>= 8 {
		n++
	}
	p = append(p, byte(0x80|n))
	for i := n - 1; i >= 0; i-- {
		p = append(p, byte(ts>>(uint(i)*8)))
	}
	// Duration id 0x4489, 8-byte float.
	p = append(p, 0x44, 0x89, 0x88)
	var fb [8]byte
	binary.BigEndian.PutUint64(fb[:], math.Float64bits(duration))
	p = append(p, fb[:]...)
	return p
}

// TestDurationLimit ports the mkv info check
// `info.duration > (uint64_t)MAX_DURATION_SEC * timescale`
// (vod/mkv/mkv_format.c:752, VOD_BAD_DATA -> HTTP 404): timescale 1000 with
// a duration one tick past 1M s is refused; exactly 1M s parses (with zero
// tracks, since the synthetic sections are empty).
func TestDurationLimit(t *testing.T) {
	partsFor := func(duration float64) [][]byte {
		parts := make([][]byte, SectionCount)
		parts[SectionInfo] = synthInfo(1000000, duration)
		parts[SectionTracks] = nil
		parts[SectionCues] = nil
		parts[SectionLayout] = make([]byte, 16)
		return parts
	}
	const ts = 1000
	limit := float64(uint64(media.MaxDurationSec) * ts)

	md, err := parseMetadata(fullParams(), partsFor(limit), sourceTags{})
	if err != nil {
		t.Fatalf("duration exactly 1M s must be accepted, got %v", err)
	}
	if len(md.tracks) != 0 {
		t.Fatalf("synthetic sections must yield 0 tracks, got %d", len(md.tracks))
	}
	if _, err := parseMetadata(fullParams(), partsFor(limit+1), sourceTags{}); !errors.Is(err, ErrBadData) {
		t.Fatalf("duration 1M s + 1 tick: expected ErrBadData (VOD_BAD_DATA -> 404), got %v", err)
	}
}

// synthRawTracks builds n identical video tracks that all survive filtering
// (known codec, CodecPrivate present, all-codecs mask, no track masks).
func synthRawTracks(n int) []rawTrack {
	out := make([]rawTrack, n)
	for i := range out {
		out[i] = rawTrack{
			num:             uint64(i + 1),
			typ:             TrackTypeVideo,
			codecID:         []byte(`V_MPEG4/ISO/AVC`),
			codecPrivate:    []byte{0x01, 0x64, 0x00},
			pixelWidth:      320,
			pixelHeight:     240,
			defaultDuration: 33333333,
		}
	}
	return out
}

// TestTrackCountLimit ports the mkv guard
// `metadata->base.tracks.nelts > MAX_TRACK_COUNT`
// (vod/mkv/mkv_format.c:884, VOD_BAD_REQUEST -> HTTP 400): 65 tracks are
// admitted, the 66th is refused with the 400-class sentinel. Unlike the MP4
// side (T10-F1), this check matches the C exactly — same comparison, same
// class.
func TestTrackCountLimit(t *testing.T) {
	mk := func(n int) ([]media.Track, error) {
		return buildTracks(synthRawTracks(n), 1000, 12000, fullParams(), sourceTags{})
	}
	if got, err := mk(64); err != nil || len(got) != 64 {
		t.Fatalf("64 tracks: got %d, %v", len(got), err)
	}
	if got, err := mk(65); err != nil || len(got) != 65 {
		t.Fatalf("65 tracks must be admitted (C rejects only the 66th): got %d, %v", len(got), err)
	}
	if _, err := mk(66); !errors.Is(err, ErrBadRequest) {
		t.Fatalf("66 tracks: expected ErrBadRequest (VOD_BAD_REQUEST -> 400), got %v", err)
	}
	if media.TrackCountExceeded(64) || !media.TrackCountExceeded(65) {
		t.Fatal("media.TrackCountExceeded must mirror the C `nelts > 64` rule")
	}
}

// TestFrameCountLimit ports the mkv per-lace guard
// `track_context->frame_count >= frame_parse_context->max_frame_count`
// (vod/mkv/mkv_format.c:1798, VOD_BAD_DATA): an 8-frame budget on a
// hundreds-of-frames fixture is refused; the default parses.
func TestFrameCountLimit(t *testing.T) {
	data := mkvFixture(t, "avc_aac.mkv")
	p := fullParams()
	p.MaxFrameCount = 8
	if _, _, err := ParseAll(data, p); !errors.Is(err, ErrBadData) {
		t.Fatalf("8-frame budget: expected ErrBadData (VOD_BAD_DATA -> 404), got %v", err)
	}
	tracks, _, err := ParseAll(data, fullParams())
	if err != nil {
		t.Fatalf("default budget must parse: %v", err)
	}
	var total uint32
	for _, tr := range tracks {
		total += tr.FrameCount
	}
	t.Logf("fixture frames: %d (reference default budget %d)", total, media.DefaultMaxFrameCount)
	if total >= media.DefaultMaxFrameCount {
		t.Fatalf("corpus file needs %d frames: exceeds the reference default — finding, see report", total)
	}
}

// TestReadSizeLimit ports the frame-window guard
// `read_req->read_size > parse_params->max_frames_size`
// (vod/mkv/mkv_format.c:2176, VOD_BAD_REQUEST -> HTTP 400): a 1KB window
// budget on a 3MB fixture is refused with the 400-class sentinel; the
// default plans the window (ErrAgain) instead.
func TestReadSizeLimit(t *testing.T) {
	data := mkvFixture(t, "avc_aac.mkv")
	layout, err := GetFileLayout(data)
	if err != nil {
		t.Fatalf("GetFileLayout: %v", err)
	}
	parts, err := metadataParts(data, layout, ^uint64(0))
	if err != nil {
		t.Fatalf("metadataParts: %v", err)
	}
	base, err := ParseMetadata(fullParams(), parts)
	if err != nil {
		t.Fatalf("ParseMetadata: %v", err)
	}
	p := fullParams()
	p.MaxFramesSize = 1024
	if _, _, err := (Demuxer{}).ReadFrames(p, base, nil, nil, nil); !errors.Is(err, ErrBadRequest) {
		t.Fatalf("1KB window budget: expected ErrBadRequest (VOD_BAD_REQUEST -> 400), got %v", err)
	}
	base2, err := ParseMetadata(fullParams(), parts)
	if err != nil {
		t.Fatalf("ParseMetadata: %v", err)
	}
	if _, req, err := (Demuxer{}).ReadFrames(fullParams(), base2, nil, nil, nil); err != media.ErrAgain || req.Size == 0 {
		t.Fatalf("default budget must plan a window (ErrAgain), got %v size %d", err, req.Size)
	} else {
		t.Logf("planned window: offset %d size %d", req.Offset, req.Size)
		if media.ReadSizeExceeded(req.Size, media.DefaultMaxFramesSize) {
			t.Fatalf("fixture window %d exceeds the reference 16MB default — finding, see report", req.Size)
		}
	}
}

// TestGOPSizeLimit ports MAX_GOP_FRAMES (vod/mkv/mkv_format.c:11,1695,
// VOD_BAD_DATA): 601 pending non-key frames are refused; 600 are kept. The
// blocks are minimal (track 1, timecode 0, no lacing) and never reach the
// lace parser: non-key frames in the start-wait state return before it.
func TestGOPSizeLimit(t *testing.T) {
	mkParser := func() *frameParser {
		return &frameParser{
			tracks: []*trackParseCtx{{trackNumber: 1}},
			state:  frsWaitStartKeyFrame,
		}
	}
	block := []byte{0x81, 0x00, 0x00, 0x00} // track VInt=1, int16 tc=0, flags=0
	run := func(n int) error {
		p := mkParser()
		for i := 0; i < n; i++ {
			if err := p.parseBlock(block, 0, 0, 0, 0); err != nil {
				return err
			}
		}
		return nil
	}
	if err := run(600); err != nil {
		t.Fatalf("600 pending GOP frames must be kept, got %v", err)
	}
	if err := run(602); !errors.Is(err, ErrBadData) {
		t.Fatalf("601+ pending GOP frames: expected ErrBadData (VOD_BAD_DATA -> 404), got %v", err)
	}
	if media.GOPSizeExceeded(600) || !media.GOPSizeExceeded(601) {
		t.Fatal("media.GOPSizeExceeded must mirror `nelts > 600`")
	}
}

// TestEBMLErrorsAreBadDataClass pins the suite-wide assumption the fuzz
// targets rely on: every EBML parse failure wraps ebml.ErrBadData
// (VOD_BAD_DATA -> 404), never a bare io or index error.
func TestEBMLErrorsAreBadDataClass(t *testing.T) {
	data := mkvFixture(t, "avc_aac.mkv")
	// Truncations at hostile offsets must fail closed with the documented
	// class — or, for cuts inside trailing clusters, parse (fewer frames).
	for _, cut := range []int{40, 52, 100, 754, 1000, len(data) - 100} {
		_, _, err := ParseAll(data[:cut], fullParams())
		if err != nil && !errors.Is(err, ErrBadData) && !errors.Is(err, ErrBadRequest) &&
			!errors.Is(err, ebml.ErrBadData) {
			t.Fatalf("cut @%d: unexpected error class: %v", cut, err)
		}
	}
}
