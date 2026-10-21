// C1 stage 2: absolute offsets and the windowed-vs-full equivalence evidence.
//
// Since stage 2, MKV Frame.Offset values are absolute file positions (the
// window's file offset is added when the frame is recorded, repinning the
// C's buffer indexes, mkv_format.c:1836). A cached table is therefore
// servable by ReadAt without retaining the parsed window.
//
// The second half of this file pins why per-request SMALL windows did NOT
// land: a windowed parse of one segment's range yields different boundary
// durations than the full table, which would change body bytes. Two root
// causes, each pinned below with a measured case:
//
//   - the D1 trailing average is request-local (tailTimecode falls back to
//     totalDuration/frameCount, which a one-frame window reports as 0);
//   - the A5 retime needs the presentation successor past the window end (a
//     stretched GOP-local duration survives where the full parse tiles 42).
package mkv

import (
	"os"
	"reflect"
	"testing"

	"github.com/kownip/vod/internal/media"
)

// readRealFixture loads tests/corpus/real/real_world_1min.mkv (277 MB),
// skipping when the real corpus is absent (unit runs without it still cover
// the synthetic fixtures; make check-real covers the file end to end).
func readRealFixture(t *testing.T) ([]byte, error) {
	t.Helper()
	data, err := os.ReadFile("../../tests/corpus/real/real_world_1min.mkv")
	if err != nil {
		return nil, err
	}
	return data, nil
}

func c1Params() media.ParseParams {
	return media.ParseParams{
		ClipTo:        media.UnboundedClipTo,
		MaxFrameCount: 1 << 20,
		MaxFramesSize: 1 << 60,
		ParseType:     media.ParseFlagFramesAll | media.ParseFlagDurationLimits | media.ParseFlagInitialPTSDelay | media.ParseFlagExtraData | media.ParseFlagSaveRawAtoms,
		CodecsMask:    ^uint64(0),
	}
}

func c1Parts(t *testing.T, data []byte) [][]byte {
	t.Helper()
	layout, err := GetFileLayout(data)
	if err != nil {
		t.Fatal(err)
	}
	parts, err := metadataParts(data, layout, ^uint64(0))
	if err != nil {
		t.Fatal(err)
	}
	return parts
}

// c1WindowedParse parses the Cues-selected window for [startMs, endMs) the
// way a per-request segment parse would, and returns the request plus the
// parsed metadata (offsets already absolute).
func c1WindowedParse(t *testing.T, data []byte, fullMD *baseMetadata, startMs, endMs uint64) (readRequest, *baseMetadata) {
	t.Helper()
	req, err := getReadFramesRequest(fullMD, startMs, endMs)
	if err != nil {
		t.Fatalf("window request [%d,%d): %v", startMs, endMs, err)
	}
	if !req.hasFrames {
		t.Fatalf("window request [%d,%d): no frames", startMs, endMs)
	}
	end := req.offset + req.size
	if end > uint64(len(data)) {
		end = uint64(len(data))
	}
	wmd, err := parseMetadata(c1Params(), c1Parts(t, data), sourceTags{})
	if err != nil {
		t.Fatal(err)
	}
	wmd.layout = fullMD.layout
	wmd.startTime, wmd.endTime = req.startTime, req.endTime
	wmd.maxFrameCount = ^uint32(0)
	if err := parseFrameWindow(data[req.offset:end], wmd, req.offset); err != nil {
		t.Fatalf("window [%d,%d): %v", req.offset, end, err)
	}
	return req, wmd
}

// selectFrames replicates httpx.sliceFrames: the first included frame is the
// first with decode-DTS start >= range start; emission runs while start <
// range end.
func selectFrames(tr *media.Track, startTick, endTick uint64) []media.Frame {
	dts := tr.FirstFrameTimeOffset
	var out []media.Frame
	for _, f := range tr.Frames {
		start := dts
		dts += uint64(f.Duration)
		if start < startTick || start >= endTick {
			continue
		}
		out = append(out, f)
	}
	return out
}

// TestC1AbsoluteOffsetsServableFromFile pins the stage-2 repinning: every
// frame of every corpus MKV (plus the real fixture) indexes inside the FILE,
// and the first video frame sits at/after the frame window's file offset
// (i.e. offsets are not window-relative). Serving is a plain data slice.
func TestC1AbsoluteOffsetsServableFromFile(t *testing.T) {
	files := []string{"avc_aac.mkv", "vp9_opus.mkv", "avc_flac.mkv"}
	for _, f := range files {
		data := corpusFile(t, f)
		tracks, md, err := ParseAll(data, c1Params())
		if err != nil {
			t.Fatalf("%s: %v", f, err)
		}
		if len(md.FrameData()) == 0 {
			t.Fatalf("%s: empty frame window", f)
		}
		for i := range tracks {
			for j := range tracks[i].Frames {
				fr := &tracks[i].Frames[j]
				if fr.Offset+uint64(fr.Size) > uint64(len(data)) {
					t.Fatalf("%s tr%d frame %d [%d,+%d) escapes file of %d",
						f, i, j, fr.Offset, fr.Size, len(data))
				}
			}
		}
		// Not window-relative: the first video frame is at/after the
		// window base (avc_aac.mkv's window starts at file offset 754).
		if tracks[0].Frames[0].Offset < md.readOffset {
			t.Fatalf("%s: first frame offset %d below window base %d (still window-relative?)",
				f, tracks[0].Frames[0].Offset, md.readOffset)
		}
		// Serving from the file bytes resolves the recorded bytes.
		r := NewMemoryReader(data)
		fr := tracks[0].Frames[0]
		r.StartFrame(&fr, 0)
		buf, done, err := r.Read()
		if err != nil || !done || uint32(len(buf)) != fr.Size {
			t.Fatalf("%s: serve frame 0: %v done=%v len=%d want=%d", f, err, done, len(buf), fr.Size)
		}
	}
}

// TestC1RealFixtureOffsetsAbsolute repeats the containment over the 277 MB
// real fixture (1443+704+704 frames): the file the synthetic corpus cannot
// stand in for.
func TestC1RealFixtureOffsetsAbsolute(t *testing.T) {
	data, err := readRealFixture(t)
	if err != nil {
		t.Skipf("real corpus absent: %v", err)
	}
	tracks, md, err := ParseAll(data, c1Params())
	if err != nil {
		t.Fatalf("ParseAll: %v", err)
	}
	t.Logf("window base=%d len=%d file=%d", md.readOffset, len(md.FrameData()), len(data))
	var n uint64
	for i := range tracks {
		n += uint64(len(tracks[i].Frames))
		for j := range tracks[i].Frames {
			fr := &tracks[i].Frames[j]
			if fr.Offset < md.readOffset || fr.Offset+uint64(fr.Size) > md.readOffset+uint64(len(md.FrameData())) {
				t.Fatalf("tr%d frame %d [%d,+%d) escapes window [%d,+%d)",
					i, j, fr.Offset, fr.Size, md.readOffset, len(md.FrameData()))
			}
		}
	}
	t.Logf("frames=%d all absolute and inside the window", n)
}

// TestC1D1TrailingDurationsExact pins deviation D1 (PLAN.md §9) exactly: the
// final frame durations derived from the next cluster's timecode / track
// default / running average — explicitly not the reference's
// mkv_estimate_next_frame_timecode value (990 ticks at 1000 Hz).
func TestC1D1TrailingDurationsExact(t *testing.T) {
	data := corpusFile(t, "avc_aac.mkv")
	tracks, _, err := ParseAll(data, c1Params())
	if err != nil {
		t.Fatalf("ParseAll: %v", err)
	}
	// Measured: video closes at the next cluster (33), audio falls back to
	// the running average (21). The reference would emit 990 here.
	if got := tracks[0].Frames[len(tracks[0].Frames)-1].Duration; got != 33 {
		t.Fatalf("video last duration = %d, want 33 (D1)", got)
	}
	last := tracks[1].Frames[len(tracks[1].Frames)-1]
	if last.Offset != 3201482 || last.Size != 289 || last.Duration != 21 {
		t.Fatalf("audio last = %+v, want {Offset:3201482 Size:289 Duration:21} (D1)", last)
	}
}

// TestC1TailWindowTrailingDurationIsRequestLocal is the item-3
// counterexample, half 1: parsing only the tail range [12000,16000) yields a
// ZERO trailing audio duration where the full table has 21. The D1 average
// fallback (totalDuration/frameCount) is request-local — a one-frame window
// has nothing to average — so a per-request tail parse cannot reproduce the
// served table, and the tail segment body (trun sample duration) would change
// bytes. Full-range windows stay until this is resolved.
func TestC1TailWindowTrailingDurationIsRequestLocal(t *testing.T) {
	data := corpusFile(t, "avc_aac.mkv")
	fullTracks, fullMD, err := ParseAll(data, c1Params())
	if err != nil {
		t.Fatalf("ParseAll: %v", err)
	}
	fullLast := fullTracks[1].Frames[len(fullTracks[1].Frames)-1]
	if fullLast.Duration != 21 {
		t.Fatalf("full audio last duration = %d, want 21", fullLast.Duration)
	}
	_, wmd := c1WindowedParse(t, data, fullMD, 12000, 16000)
	if n := len(wmd.tracks[0].Frames); n != 0 {
		t.Fatalf("tail window video frames = %d, want 0 (video ends at 12000)", n)
	}
	if n := len(wmd.tracks[1].Frames); n != 1 {
		t.Fatalf("tail window audio frames = %d, want 1", n)
	}
	got := wmd.tracks[1].Frames[0]
	if got.Offset != fullLast.Offset || got.Size != fullLast.Size {
		t.Fatalf("tail window frame = %+v, want same sample as full %+v", got, fullLast)
	}
	if got.Duration != 0 {
		t.Fatalf("tail window trailing duration = %d, want 0 (request-local average)", got.Duration)
	}
}

// TestC1WindowedRetimeNeedsSuccessorPastWindow is the item-3 counterexample,
// half 2: on the real fixture, the window for [8000,12000) (aligned
// [8467,12095)) tiles frame @56952295 at 125 ticks where the full table has
// 42, and selects 85 video frames where the full table selects 87. The A5
// retime needs the presentation successor past the window end; inside the
// window the frame keeps its stretched GOP-local close. Same consequence:
// per-request windows would change segment timestamps.
func TestC1WindowedRetimeNeedsSuccessorPastWindow(t *testing.T) {
	data, err := readRealFixture(t)
	if err != nil {
		t.Skipf("real corpus absent: %v", err)
	}
	fullTracks, fullMD, err := ParseAll(data, c1Params())
	if err != nil {
		t.Fatalf("ParseAll: %v", err)
	}
	req, wmd := c1WindowedParse(t, data, fullMD, 8000, 12000)
	fullSel := selectFrames(&fullTracks[0], req.startTime, req.endTime)
	gotSel := selectFrames(&wmd.tracks[0], req.startTime, req.endTime)
	if len(fullSel) != 87 || len(gotSel) != 85 {
		t.Fatalf("selected video frames: full=%d windowed=%d, want 87/85", len(fullSel), len(gotSel))
	}
	// The same sample (offset 56952295, 265781 B) tiles differently.
	var fullDur, winDur uint32 = 1<<31 - 1, 1<<31 - 1
	for _, f := range fullSel {
		if f.Offset == 56952295 {
			fullDur = f.Duration
		}
	}
	for _, f := range gotSel {
		if f.Offset == 56952295 {
			winDur = f.Duration
		}
	}
	if fullDur != 42 || winDur != 125 {
		t.Fatalf("frame @56952295 durations: full=%d windowed=%d, want 42/125", fullDur, winDur)
	}
	if reflect.DeepEqual(fullSel, gotSel) {
		t.Fatal("windowed selection unexpectedly equals the full selection")
	}
}

// TestC1TailPastLastCueReadsLastCluster verifies the getReadFramesRequest
// tail fix kept from the baseline: a range past the last cue but within the
// file reads from the last REAL cluster, not the sentinel (which stores
// nothing at segmentSize). The C aligns to the sentinel and fails with "end
// cue pos is less than start cue pos", 404ing servable tail frames.
func TestC1TailPastLastCueReadsLastCluster(t *testing.T) {
	// Synthetic: two cues, range past the last cue time.
	synth := &baseMetadata{
		tracks: []media.Track{
			{MediaInfo: media.MediaInfo{TrackID: 1}},
		},
		duration: 2000,
		layout:   fileLayout{segmentSize: 200},
		cues: []cueEntry{
			{track: 1, time: 0, clusterPos: 0},
			{track: 1, time: 1000, clusterPos: 100},
		},
	}
	req, err := getReadFramesRequest(synth, 1500, 1800)
	if err != nil {
		t.Fatalf("request: %v", err)
	}
	if !req.hasFrames {
		t.Fatal("expected frames (tail past last cue)")
	}
	if req.offset != 100 {
		t.Fatalf("tail offset = %d, want 100 (last real cluster, not the sentinel at 200)", req.offset)
	}
	// Real fixture: [60143,64000) ends past the duration (60184) and past
	// the last cue; the request still plans the last cluster's window.
	data, err := readRealFixture(t)
	if err != nil {
		t.Skipf("real corpus absent: %v", err)
	}
	_, fullMD, err := ParseAll(data, c1Params())
	if err != nil {
		t.Fatalf("ParseAll: %v", err)
	}
	treq, err := getReadFramesRequest(fullMD, 60143, 64000)
	if err != nil {
		t.Fatalf("tail request: %v", err)
	}
	if !treq.hasFrames {
		t.Fatal("expected frames for the file tail")
	}
	if treq.offset != 289714090 {
		t.Fatalf("tail offset = %d, want 289714090 (last real cluster)", treq.offset)
	}
	if treq.offset+treq.size < uint64(len(data)) {
		t.Fatalf("tail window [%d,+%d) does not reach EOF %d", treq.offset, treq.size, len(data))
	}
}
