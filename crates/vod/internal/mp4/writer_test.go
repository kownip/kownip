// Writer gate tests: init segments and single-track fragment headers
// byte-identical to the reference; multi-track structural invariants;
// synthesised-stsd structure.
//
// Reference bytes live in testdata/ref (fetched from the faithful reference
// at :8001, see the file header there). These tests run offline: headers are
// compared to checked-in reference headers, and mdat payloads are compared
// against the corpus source file the frames were parsed from. Full-fragment
// byte identity (header + mdat) is additionally proven in shell by
// concatenating the two (see the T4 report).
//
// Timescale note: every track is normalised to 90000 before building,
// mirroring ngx_http_vod_update_timescale (ngx_http_vod_module.c:2833),
// which the serving path (T8) performs. rescaleTrack ports the single-part,
// no-clip case of ngx_http_vod_update_track_timescale (:2686-2830).
package mp4

import (
	"bytes"
	"encoding/binary"
	"os"
	"path/filepath"
	"testing"

	"github.com/kownip/vod/internal/media"
)

func refBytes(t *testing.T, name string) []byte {
	t.Helper()
	b, err := os.ReadFile(filepath.Join("testdata", "ref", name))
	if err != nil {
		t.Fatalf("read testdata/ref/%s: %v", name, err)
	}
	return b
}

func corpusBytes(t *testing.T, fixture string) []byte {
	t.Helper()
	b, err := os.ReadFile(filepath.Join("..", "..", "tests", "corpus", "files", fixture))
	if err != nil {
		t.Fatalf("read corpus %s: %v", fixture, err)
	}
	return b
}

func parseTracks(t *testing.T, fixture string) ([]byte, []media.Track) {
	t.Helper()
	data := corpusBytes(t, fixture)
	ta, err := ParseFile(data, ParseOptions{})
	if err != nil {
		t.Fatalf("ParseFile %s: %v", fixture, err)
	}
	var out []media.Track
	for _, tr := range ta.Tracks {
		out = append(out, tr)
	}
	return data, out
}

// rescaleTrack ports the single-part, no-clip_to fast path of
// ngx_http_vod_update_track_timescale (ngx_http_vod_module.c:2686-2830):
// cumulative-DTS rescale of durations, absolute-PTS rescale of pts_delay,
// and the media-info rescales. first_frame_time_offset starts at the
// track's own value (0 for full-file parses).
func rescaleTrack(tr media.Track, newTs uint32) media.Track {
	out := tr
	curTs := tr.MediaInfo.Timescale
	out.Frames = append([]media.Frame(nil), tr.Frames...)
	dts := tr.FirstFrameTimeOffset
	scaled := media.RescaleTime(dts, curTs, newTs)
	out.FirstFrameTimeOffset = scaled
	var total uint64
	for i := range out.Frames {
		f := &out.Frames[i]
		scaledPts := media.RescaleTime(dts+uint64(f.PTSDelay), curTs, newTs)
		f.PTSDelay = uint32(scaledPts - scaled)
		dts += uint64(f.Duration)
		next := media.RescaleTime(dts, curTs, newTs)
		f.Duration = uint32(next - scaled)
		scaled = next
		total += uint64(f.Duration)
	}
	out.TotalFramesDuration = total
	out.TotalFramesSize = tr.TotalFramesSize
	out.MediaInfo.Timescale = newTs
	out.MediaInfo.FramesTimescale = newTs
	out.MediaInfo.Duration = media.RescaleTime(tr.MediaInfo.Duration, curTs, newTs)
	out.MediaInfo.FullDuration = media.RescaleTime(tr.MediaInfo.FullDuration, curTs, newTs)
	if out.MediaInfo.Video != nil {
		out.MediaInfo.Video.InitialPTSDelay = uint32(media.RescaleTime(uint64(tr.MediaInfo.Video.InitialPTSDelay), curTs, newTs))
		if tr.MediaInfo.MinFrameDuration != 0 {
			out.MediaInfo.MinFrameDuration = uint32(media.RescaleTime(uint64(tr.MediaInfo.MinFrameDuration), curTs, newTs))
		}
	}
	return out
}

// window slices frames whose DTS falls in [start, end) (media timescale
// units), the reference's range-start-inclusive semantics. It also returns
// the DTS of the first included frame: when start falls mid-frame the walk
// skips whole samples, so the first emitted DTS is past start (this is why
// audio seg1 starts at 360960, not 360000).
func window(frames []media.Frame, start, end uint64) ([]media.Frame, uint64) {
	var dts uint64
	var out []media.Frame
	var first uint64
	firstSet := false
	for _, f := range frames {
		if dts >= start && dts < end {
			if !firstSet {
				first, firstSet = dts, true
			}
			out = append(out, f)
		}
		dts += uint64(f.Duration)
	}
	return out, first
}

// windowedTrack rescales a whole parsed track to 90k and slices the segment
// window [segStart, segEnd). It returns the track with window frames,
// window-relative FirstFrameTimeOffset reset to segStart (the reference's
// range-start semantics: first_frame_time_offset is the range start, which
// here equals the first frame's DTS since windows tile exactly), and the
// window totals.
func windowedTrack(tr media.Track, segStart, segEnd uint64) media.Track {
	r := rescaleTrack(tr, media.DASHTimescale)
	w, first := window(r.Frames, segStart, segEnd)
	var size, dur uint64
	for i := range w {
		size += uint64(w[i].Size)
		dur += uint64(w[i].Duration)
	}
	r.Frames = w
	r.FrameCount = uint32(len(w))
	r.TotalFramesSize = size
	r.TotalFramesDuration = dur
	r.FirstFrameIndex = 0
	r.FirstFrameTimeOffset = first
	return r
}

// initDurationMillis mirrors the writer input: max over the included tracks
// of the ms duration, exactly what the reference's mvhd duration encodes
// (duration = ms * (timescale/1000)).
func initDurationMillis(tracks []media.Track) uint64 {
	var max uint64
	for i := range tracks {
		ms := media.RescaleTime(tracks[i].TotalFramesDuration, tracks[i].MediaInfo.Timescale, 1000)
		if ms > max {
			max = ms
		}
	}
	return max
}

func trackByType(tracks []media.Track, mt media.MediaType) media.Track {
	for _, t := range tracks {
		if t.MediaInfo.MediaType == mt {
			return t
		}
	}
	panic("no such track")
}

// NOTE (historical): this file used to carry a fixInitial workaround for a
// reader bug in ctts handling - the reader read the entry's COUNT where the C
// reads its composition OFFSET (mp4_parser.c:1211,1321), leaving
// initial_pts_delay at 1 instead of 1024. The reader is fixed, the golden schema
// now records initial_pts_delay (derived independently from the ctts bytes) so
// the regression is gated, and the workaround is gone.

func TestInitSegmentsByteIdentical(t *testing.T) {
	cases := []struct {
		fixture string
		mode    InitSegmentMode
		version uint32
		pick    func([]media.Track) []media.Track
		durMs   uint64
		ref     string
	}{
		{"avc_aac.mp4", InitModeHLSFMP4, 1,
			func(tr []media.Track) []media.Track { return rescaledAll(tr) }, 12021, "init-hls-avc_aac.mp4"},
		{"hevc_aac.mp4", InitModeHLSFMP4, 1,
			func(tr []media.Track) []media.Track { return rescaledAll(tr) }, 12021, "init-hls-hevc_aac.mp4"},
		{"avc_aac.mp4", InitModeDASH, 1,
			func(tr []media.Track) []media.Track {
				return []media.Track{rescaleTrack(trackByType(tr, media.MediaTypeVideo), 90000)}
			}, 12000, "init-dash-avc_aac-v1.mp4"},
		{"avc_aac.mp4", InitModeDASH, 2,
			func(tr []media.Track) []media.Track {
				return []media.Track{rescaleTrack(trackByType(tr, media.MediaTypeAudio), 90000)}
			}, 12021, "init-dash-avc_aac-a1.mp4"},
		{"hevc_aac.mp4", InitModeDASH, 1,
			func(tr []media.Track) []media.Track {
				return []media.Track{rescaleTrack(trackByType(tr, media.MediaTypeVideo), 90000)}
			}, 12000, "init-dash-hevc_aac-v1.mp4"},
		{"hevc_aac.mp4", InitModeDASH, 2,
			func(tr []media.Track) []media.Track {
				return []media.Track{rescaleTrack(trackByType(tr, media.MediaTypeAudio), 90000)}
			}, 12021, "init-dash-hevc_aac-a1.mp4"},
	}
	for _, c := range cases {
		_, tracks := parseTracks(t, c.fixture)
		got, err := BuildInitSegment(InitSegmentParams{
			Tracks:         c.pick(tracks),
			Version:        c.version,
			DurationMillis: c.durMs,
			Mode:           c.mode,
		})
		if err != nil {
			t.Fatalf("%s: BuildInitSegment: %v", c.ref, err)
		}
		want := refBytes(t, c.ref)
		if !bytes.Equal(got, want) {
			t.Fatalf("%s: %d bytes, first diff at %d (want len %d)", c.ref, len(got), firstDiff(got, want), len(want))
		}
		// The duration inputs above are the reference's own values; assert
		// the ms-derivation rule reproduces them so T8 can compute them.
		if d := initDurationMillis(c.pick(tracks)); d != c.durMs {
			t.Fatalf("%s: initDurationMillis = %d, want %d", c.ref, d, c.durMs)
		}
	}
}

func rescaledAll(tracks []media.Track) []media.Track {
	out := make([]media.Track, len(tracks))
	for i, tr := range tracks {
		out[i] = rescaleTrack(tr, 90000)
	}
	return out
}

func firstDiff(a, b []byte) int {
	for i := 0; i < len(a) && i < len(b); i++ {
		if a[i] != b[i] {
			return i
		}
	}
	return min(len(a), len(b))
}

// fileReader is the test SampleReader: frame bytes straight from the source
// file, the serving path's read-cache behaviour in miniature.
type fileReader struct {
	data []byte
}

func (r fileReader) ReadFrame(f *media.Frame) ([]byte, error) {
	return r.data[f.Offset : f.Offset+uint64(f.Size)], nil
}

// singleFrag builds the single-track FragmentParams the serving path would:
// window slice, tfdt = the window's first DTS (decode time), sidx EPT from
// the window start + first pts - initial, rescaled file-global initial
// (reader value; gated by the golden schema).
func singleFrag(tr media.Track, segIdx uint32, version uint32, segStart, segEnd uint64, rawFirstOffset uint32) FragmentParams {
	w := windowedTrack(tr, segStart, segEnd)
	// the reader supplies the initial delay in raw timescale; windowedTrack
	// already rescaled, so set the rescaled value directly.
	var initial uint32
	if w.MediaInfo.Video != nil {
		initial = uint32(media.RescaleTime(uint64(rawFirstOffset), tr.MediaInfo.Timescale, media.DASHTimescale))
		w.MediaInfo.Video.InitialPTSDelay = initial
	}
	var tfdt, ept uint64
	if len(w.Frames) > 0 {
		tfdt = w.FirstFrameTimeOffset
		ept = w.FirstFrameTimeOffset + uint64(w.Frames[0].PTSDelay) - uint64(initial)
	}
	var size, dur uint64
	for i := range w.Frames {
		size += uint64(w.Frames[i].Size)
		dur += uint64(w.Frames[i].Duration)
	}
	return FragmentParams{
		SegmentIndex: segIdx,
		Version:      version,
		Tracks: []FragmentTrack{{
			Info:                w.MediaInfo,
			Frames:              w.Frames,
			FirstFrameIndex:     w.FirstFrameIndex,
			TotalFrameCount:     uint32(len(w.Frames)),
			TotalFrameSize:      size,
			TotalFramesDuration: dur,

			EarliestPresentationTime: tfdt,
		}},
		EarliestPresentationTime: ept,
		InitialPTSDelay:          initial,
	}
}

func TestSingleTrackFragmentHeadersByteIdentical(t *testing.T) {
	cases := []struct {
		fixture          string
		mt               media.MediaType
		segIdx           uint32
		segStart, segEnd uint64
		rawFirstOffset   uint32
		ref              string
		// refTfdt/wantTfdt differ only for the G10 fix: the reference's
		// tfdt carries the first sample's composition offset minus the
		// initial delay (hevc seg1: 357000), which repeats segment 0's last
		// DTS. We write the decode time (360000). wantTfdt patches the
		// reference capture before the byte comparison so every other byte
		// of the header (styp, sidx, moof, tfhd, trun) stays pinned.
		refTfdt, wantTfdt uint32
	}{
		{"avc_aac.mp4", media.MediaTypeVideo, 0, 0, 360000, 0, "hdr-avc_aac-v1-s0.bin", 0, 0},
		{"avc_aac.mp4", media.MediaTypeVideo, 1, 360000, 720000, 0, "hdr-avc_aac-v1-s1.bin", 360000, 360000},
		{"avc_aac.mp4", media.MediaTypeAudio, 0, 0, 360000, 0, "hdr-avc_aac-a1-s0.bin", 0, 0},
		{"avc_aac.mp4", media.MediaTypeAudio, 1, 360000, 720000, 0, "hdr-avc_aac-a1-s1.bin", 360000, 360000},
		{"hevc_aac.mp4", media.MediaTypeVideo, 0, 0, 360000, 1024, "hdr-hevc_aac-v1-s0.bin", 0, 0},
		{"hevc_aac.mp4", media.MediaTypeVideo, 1, 360000, 720000, 1024, "hdr-hevc_aac-v1-s1.bin", 357000, 360000},
		{"hevc_aac.mp4", media.MediaTypeAudio, 0, 0, 360000, 0, "hdr-hevc_aac-a1-s0.bin", 0, 0},
		{"hevc_aac.mp4", media.MediaTypeAudio, 1, 360000, 720000, 0, "hdr-hevc_aac-a1-s1.bin", 360000, 360000},
	}
	for _, c := range cases {
		data, tracks := parseTracks(t, c.fixture)
		tr := trackByType(tracks, c.mt)
		p := singleFrag(tr, c.segIdx, 2, c.segStart, c.segEnd, c.rawFirstOffset)
		header, mdatSize, err := BuildFragmentHeader(p)
		if err != nil {
			t.Fatalf("%s: BuildFragmentHeader: %v", c.ref, err)
		}
		want := refBytes(t, c.ref)
		if c.refTfdt != c.wantTfdt {
			want = patchTfdt(t, want, c.refTfdt, c.wantTfdt)
		}
		if !bytes.Equal(header, want) {
			t.Fatalf("%s: header %d bytes, first diff at %d (want %d)", c.ref, len(header), firstDiff(header, want), len(want))
		}
		// mdat payload: concatenated source bytes for the window frames.
		var payload []byte
		for i := range p.Tracks[0].Frames {
			f := &p.Tracks[0].Frames[i]
			payload = append(payload, data[f.Offset:f.Offset+uint64(f.Size)]...)
		}
		if uint64(len(payload))+8 != mdatSize {
			t.Fatalf("%s: mdatSize %d != 8 + payload %d", c.ref, mdatSize, len(payload))
		}
		// WriteFragment streams header + the same bytes through a
		// SegmentWriter: proves the streaming path emits identical bytes.
		var buf bytes.Buffer
		sw := &media.SegmentWriter{WriteTail: func(b []byte) error { _, err := buf.Write(b); return err }}
		if err := WriteFragment(sw, p, fileReader{data}); err != nil {
			t.Fatalf("%s: WriteFragment: %v", c.ref, err)
		}
		if !bytes.Equal(buf.Bytes(), append(header, payload...)) {
			t.Fatalf("%s: WriteFragment output differs from header+payload", c.ref)
		}
	}
}

// patchTfdt rewrites the single-track header's tfdt value in a reference
// capture, asserting the capture carries the value the case documents. It
// exists only for the documented G10 divergence; every other byte is still
// compared against the untouched reference bytes.
func patchTfdt(t *testing.T, header []byte, refTfdt, wantTfdt uint32) []byte {
	t.Helper()
	i := bytes.Index(header, []byte("tfdt"))
	if i < 4 || i+12 > len(header) {
		t.Fatalf("no tfdt box in the reference header")
	}
	if got := binary.BigEndian.Uint32(header[i+8 : i+12]); got != refTfdt {
		t.Fatalf("reference tfdt = %d, want %d (golden changed?)", got, refTfdt)
	}
	out := append([]byte(nil), header...)
	binary.BigEndian.PutUint32(out[i+8:i+12], wantTfdt)
	return out
}

// TestSingleTrackTfdtContinuity pins the segment-chain invariant: tfdt is
// baseMediaDecodeTime, so tfdt(N+1) - tfdt(N) == the decode duration of
// segment N, for every content including B-frame reordering. The sidx
// earliest_presentation_time is a different clock and keeps its own rule
// (first DTS + first composition offset - initial delay).
func TestSingleTrackTfdtContinuity(t *testing.T) {
	for _, fx := range []string{"avc_aac.mp4", "hevc_aac.mp4"} {
		_, tracks := parseTracks(t, fx)
		for _, mt := range []media.MediaType{media.MediaTypeVideo, media.MediaTypeAudio} {
			tr := trackByType(tracks, mt)
			rawOff := uint32(0)
			if fx == "hevc_aac.mp4" && mt == media.MediaTypeVideo {
				rawOff = 1024
			}
			p0 := singleFrag(tr, 0, 2, 0, 360000, rawOff)
			p1 := singleFrag(tr, 1, 2, 360000, 720000, rawOff)
			var dur0 uint64
			for i := range p0.Tracks[0].Frames {
				dur0 += uint64(p0.Tracks[0].Frames[i].Duration)
			}
			if got := p0.Tracks[0].EarliestPresentationTime; got != 0 {
				t.Fatalf("%s mt=%d: seg0 tfdt %d, want 0", fx, mt, got)
			}
			if got := p1.Tracks[0].EarliestPresentationTime; got != dur0 {
				t.Fatalf("%s mt=%d: seg1 tfdt %d != seg0 duration %d", fx, mt, got, dur0)
			}
			if fx == "hevc_aac.mp4" && mt == media.MediaTypeVideo {
				// The reference (and our sidx) says 357000 because the first
				// sample's composition offset is not the initial one; tfdt
				// must not follow it (G10).
				sidxEPT := dur0 + uint64(p1.Tracks[0].Frames[0].PTSDelay) - uint64(p1.InitialPTSDelay)
				if p1.EarliestPresentationTime != sidxEPT || sidxEPT == dur0 {
					t.Fatalf("%s mt=%d: sidx EPT %d, want the presentation clock %d (tfdt %d)",
						fx, mt, p1.EarliestPresentationTime, sidxEPT, dur0)
				}
			}
		}
	}
}

// TestTrunV0AndStypV1 pins the version<2 single-track flavour (HLS-style
// URLs carry no x-token): 28-byte iso6 styp and trun version 0 for video.
// No reference file serves this combination for these fixtures, so the
// assertions are structural (sizes, brands, version bytes).
func TestTrunV0AndStypV1(t *testing.T) {
	_, tracks := parseTracks(t, "avc_aac.mp4")
	tr := trackByType(tracks, media.MediaTypeVideo)
	p := singleFrag(tr, 0, 1, 0, 360000, 0)
	header, _, err := BuildFragmentHeader(p)
	if err != nil {
		t.Fatal(err)
	}
	if len(header) < 28 || string(header[4:8]) != "styp" {
		t.Fatalf("expected styp first, got %q", header[4:8])
	}
	if got := int(header[0])<<24 | int(header[1])<<16 | int(header[2])<<8 | int(header[3]); got != 28 {
		t.Fatalf("v1 styp size = %d, want 28", got)
	}
	if string(header[8:12]) != "iso6" {
		t.Fatalf("v1 styp major = %q, want iso6", header[8:12])
	}
	// trun version byte: find moof, walk to trun.
	moof := bytes.Index(header, []byte("moof")) - 4
	trun := bytes.Index(header[moof:], []byte("trun")) + moof + 8
	if ver := header[trun]; ver != 0 {
		t.Fatalf("v1 video trun version = %d, want 0", ver)
	}
}
