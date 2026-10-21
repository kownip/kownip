package mkv

import (
	"crypto/sha256"
	"errors"
	"fmt"
	"os"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/testutil"
)

func fullParams() media.ParseParams {
	return media.ParseParams{CodecsMask: ^uint64(0)}
}

func corpusFile(t *testing.T, name string) []byte {
	t.Helper()
	data, err := os.ReadFile("../../tests/corpus/files/" + name)
	if err != nil {
		t.Fatalf("corpus %s: %v", name, err)
	}
	return data
}

// checkInputHash guards against corpus drift: a regenerated fixture with
// different bytes silently invalidates every golden.
func checkInputHash(t *testing.T, g *testutil.Golden, data []byte) {
	t.Helper()
	sum := fmt.Sprintf("%x", sha256.Sum256(data))
	if sum != g.InputSHA256 {
		t.Fatalf("fixture %s sha256 %s, golden wants %s (corpus drift?)",
			g.Fixture, sum, g.InputSHA256)
	}
}

func goldenMediaType(s string) media.MediaType {
	switch s {
	case "video":
		return media.MediaTypeVideo
	case "audio":
		return media.MediaTypeAudio
	}
	return media.MediaTypeNone
}

// TestGoldens compares every fixture track against its ffprobe golden with
// CompareTrack, passing AssumeLastDurationIsEstimated for the derived final
// duration (PLAN.md §13.1).
func TestGoldens(t *testing.T) {
	for _, fixture := range []string{"avc_aac.mkv", "vp9_opus.mkv", "avc_flac.mkv"} {
		t.Run(fixture, func(t *testing.T) {
			data := corpusFile(t, fixture)
			g := testutil.LoadGolden(t, "testdata/frames/"+fixture+".json")
			checkInputHash(t, g, data)
			tracks, _, err := ParseAll(data, fullParams())
			if err != nil {
				t.Fatalf("ParseAll: %v", err)
			}
			if len(tracks) != len(g.Tracks) {
				t.Fatalf("got %d tracks, want %d", len(tracks), len(g.Tracks))
			}
			for i, want := range g.Tracks {
				got := tracks[i]
				if got.MediaInfo.MediaType != goldenMediaType(want.MediaType) {
					t.Fatalf("track %d: media type %d, want %s", i, got.MediaInfo.MediaType, want.MediaType)
				}
				if got.MediaInfo.Timescale != 1000 {
					t.Fatalf("track %d: timescale %d, want 1000", i, got.MediaInfo.Timescale)
				}
				testutil.CompareTrack(t, fmt.Sprintf("%s track %d", fixture, i),
					got.Frames, &want, testutil.CompareOptions{AssumeLastDurationIsEstimated: true})
			}
		})
	}
}

// TestLastFrameDurationD1 pins deviation D1 (PLAN.md §9): the final frame's
// duration is derived from the next cluster's timecode / track default —
// within one frame duration of the golden value — and is explicitly NOT the
// reference's mkv_estimate_next_frame_timecode value (89100 ticks at 90kHz =
// 990 ticks at the track's 1000Hz timescale).
func TestLastFrameDurationD1(t *testing.T) {
	const referenceBugTicks = 990 // 89100 * 1000/90000: the 0.99s last frame
	for _, fixture := range []string{"avc_aac.mkv", "vp9_opus.mkv", "avc_flac.mkv"} {
		t.Run(fixture, func(t *testing.T) {
			data := corpusFile(t, fixture)
			g := testutil.LoadGolden(t, "testdata/frames/"+fixture+".json")
			tracks, _, err := ParseAll(data, fullParams())
			if err != nil {
				t.Fatalf("ParseAll: %v", err)
			}
			for i, want := range g.Tracks {
				frames := tracks[i].Frames
				gotLast := frames[len(frames)-1].Duration
				wantLast := want.Frames[len(want.Frames)-1].Duration
				oneFrame := want.Frames[len(want.Frames)-2].Duration
				if diff := int64(gotLast) - int64(wantLast); diff < -int64(oneFrame) || diff > int64(oneFrame) {
					t.Fatalf("track %d: last duration %d, want %d ± %d (one frame)",
						i, gotLast, wantLast, oneFrame)
				}
				if gotLast == referenceBugTicks {
					t.Fatalf("track %d: last duration %d equals the reference's buggy estimate (D1)", i, gotLast)
				}
				// The reference bug inflated the total by ~one second; the
				// derived total must stay within a frame of the golden.
				var total uint64
				for _, f := range frames {
					total += uint64(f.Duration)
				}
				if d := int64(total) - int64(want.TotalDuration); d < -int64(oneFrame) || d > int64(oneFrame) {
					t.Fatalf("track %d: total duration %d, want %d", i, total, want.TotalDuration)
				}
			}
		})
	}
}

// TestCuesLessRejected asserts the pipe-written fixture is rejected with the
// reference's error class (mkv_get_file_layout: segment size is unknown —
// mkv_format.c:520-525). Classification: VOD_BAD_DATA (→ HTTP 404), carried
// here by ErrBadData; the unknown-size Segment is a corrupt-for-VOD input,
// not a bad request.
func TestCuesLessRejected(t *testing.T) {
	data := corpusFile(t, "avc_aac_nocues.mkv")
	_, _, err := ParseAll(data, fullParams())
	if err == nil {
		t.Fatal("expected rejection of unknown Segment size, got nil")
	}
	if !strings.Contains(err.Error(), "segment size is unknown") {
		t.Fatalf("error %q does not match the reference's class %q", err,
			"mkv_get_file_layout: segment size is unknown")
	}
	if !errors.Is(err, ErrBadData) {
		t.Fatalf("error %v is not ErrBadData (VOD_BAD_DATA → 404)", err)
	}
	if !errors.Is(err, ErrUnknownSegmentSize) {
		t.Fatalf("error %v is not ErrUnknownSegmentSize", err)
	}
}

// TestGetReadFramesRequestExtra covers both extra-read forms
// (mkv_format.c:1156-1177). The corpus cues index video only, so the fixture
// itself exercises the proportional ~1s window; a synthetic two-track index
// pins the fixed 51-byte form exactly.
func TestGetReadFramesRequestExtra(t *testing.T) {
	data := corpusFile(t, "avc_aac.mkv")
	layout, err := GetFileLayout(data)
	if err != nil {
		t.Fatalf("layout: %v", err)
	}
	parts, err := metadataParts(data, layout, ^uint64(0))
	if err != nil {
		t.Fatalf("parts: %v", err)
	}
	md, err := parseMetadata(fullParams(), parts, sourceTags{})
	if err != nil {
		t.Fatalf("metadata: %v", err)
	}
	md.layout = *layout
	for _, ce := range md.cues {
		if ce.track != 1 {
			t.Fatalf("expected video-only cues, got track %d", ce.track)
		}
	}

	// Audio missing from the index → proportional window, far larger than 51.
	req, err := getReadFramesRequest(md, 0, md.duration)
	if err != nil {
		t.Fatalf("request: %v", err)
	}
	if !req.hasFrames {
		t.Fatal("expected frames")
	}
	if extra := req.size - (md.layout.segmentSize - 702); extra <= readFramesExtraSize {
		t.Fatalf("proportional extra = %d, want >> %d", extra, readFramesExtraSize)
	}

	// Synthetic: both tracks indexed → exactly 51 bytes.
	synth := &baseMetadata{
		tracks: []media.Track{
			{MediaInfo: media.MediaInfo{TrackID: 1}},
			{MediaInfo: media.MediaInfo{TrackID: 2}},
		},
		duration: 2000,
		layout:   fileLayout{segmentSize: 200},
		cues: []cueEntry{
			{track: 1, time: 0, clusterPos: 0},
			{track: 2, time: 0, clusterPos: 0},
			{track: 1, time: 1000, clusterPos: 100},
			{track: 2, time: 1000, clusterPos: 100},
		},
	}
	sreq, err := getReadFramesRequest(synth, 0, 2000)
	if err != nil {
		t.Fatalf("request: %v", err)
	}
	if !sreq.hasFrames {
		t.Fatal("expected frames")
	}
	// Window: [0, sentinel 200) + 51.
	if sreq.offset != 0 || sreq.size != 200+readFramesExtraSize {
		t.Fatalf("got [%d, +%d), want [0, +%d)", sreq.offset, sreq.size, 200+readFramesExtraSize)
	}

	// Synthetic, one track missing → exact proportional formula:
	// size=200 over segmentDuration=2000 → extra = 200*1000/2000 = 100.
	synth.cues = []cueEntry{
		{track: 1, time: 0, clusterPos: 0},
		{track: 1, time: 1000, clusterPos: 100},
	}
	preq, err := getReadFramesRequest(synth, 0, 2000)
	if err != nil {
		t.Fatalf("request: %v", err)
	}
	if preq.size != 200+100 {
		t.Fatalf("got size %d, want %d (base 200 + proportional 100)", preq.size, 300)
	}
}

// TestDemuxerTwoCallFlow drives the media.Demuxer interface end to end:
// identify → metadata reads (with a short first buffer, exercising ErrAgain)
// → parse → frame request (ErrAgain) → frame tables.
func TestDemuxerTwoCallFlow(t *testing.T) {
	data := corpusFile(t, "avc_aac.mkv")
	var d Demuxer
	if d.ID() != media.FormatIDMKV || d.Name() != "mkv" {
		t.Fatalf("id/name = %v/%q", d.ID(), d.Name())
	}
	mr, err := d.InitMetadataReader(data[:4096], 8<<20)
	if err != nil {
		t.Fatalf("identify: %v", err)
	}
	// Short head buffer → ErrAgain asking for the section.
	if _, _, err := mr.ReadMetadata(0, data[:4096]); !errors.Is(err, media.ErrAgain) {
		t.Fatalf("short read: expected ErrAgain, got %v", err)
	}
	parts, _, err := mr.ReadMetadata(0, data)
	if err != nil {
		t.Fatalf("metadata: %v", err)
	}
	base, err := d.ParseMetadata(fullParams(), parts)
	if err != nil {
		t.Fatalf("parse: %v", err)
	}
	pp := fullParams()
	pp.MaxFramesSize = 1 << 30
	_, req, err := d.ReadFrames(pp, base, nil, nil, nil)
	if !errors.Is(err, media.ErrAgain) {
		t.Fatalf("frame request: expected ErrAgain, got %v", err)
	}
	// Serve the requested window (clamped to the file, as a short final read
	// would be); offsets are recorded absolute (C1 stage 2), so frame
	// [Offset, Offset+Size) indexes data, with the window covering
	// [req.Offset, req.Offset+len(window)).
	window := data[req.Offset:]
	if uint64(len(window)) > req.Size {
		window = window[:req.Size]
	}
	arr, _, err := d.ReadFrames(pp, base, nil, nil, window)
	if err != nil {
		t.Fatalf("frames: %v", err)
	}
	if arr.TotalTrackCount != 2 {
		t.Fatalf("tracks = %d, want 2", arr.TotalTrackCount)
	}
	if len(arr.Tracks[0].Frames) != 360 || len(arr.Tracks[1].Frames) != 564 {
		t.Fatalf("frames = %d/%d, want 360/564",
			len(arr.Tracks[0].Frames), len(arr.Tracks[1].Frames))
	}
}

// TestIdentifyRejectsMP4: an MP4 head is not ours (VOD_NOT_FOUND contract).
func TestIdentifyRejectsMP4(t *testing.T) {
	data := corpusFile(t, "avc_aac.mp4")
	if _, err := InitMetadataReader(data, 8<<20); !errors.Is(err, media.ErrNotThisFormat) {
		t.Fatalf("expected ErrNotThisFormat, got %v", err)
	}
}

// TestMemoryReader serves absolute file offsets without ErrAgain.
func TestMemoryReader(t *testing.T) {
	data := corpusFile(t, "avc_aac.mkv")
	tracks, md, err := ParseAll(data, fullParams())
	if err != nil {
		t.Fatalf("ParseAll: %v", err)
	}
	// Offsets are absolute file positions since C1 stage 2 (rebased at parse
	// time; the C records buffer indexes, mkv_format.c:1836). Serve from the
	// file bytes; the retained window only covers [readOffset, ...).
	win := md.FrameData()
	if len(win) == 0 {
		t.Fatal("empty frame window")
	}
	r := NewMemoryReader(data)
	f := tracks[0].Frames[0]
	if f.Offset+uint64(f.Size) > uint64(len(data)) {
		t.Fatalf("frame [%d,+%d) outside file of %d", f.Offset, f.Size, len(data))
	}
	r.StartFrame(&f, 0)
	r.StartFrame(&f, 0)
	buf, done, err := r.Read()
	if err != nil || !done {
		t.Fatalf("read = %v, %v", buf != nil, err)
	}
	if uint32(len(buf)) != f.Size {
		t.Fatalf("read %d bytes, frame size %d", len(buf), f.Size)
	}
	if len(buf) < 4 {
		t.Fatal("short frame")
	}
}
