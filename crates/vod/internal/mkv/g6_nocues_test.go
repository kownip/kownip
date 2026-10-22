package mkv

// Backlog G6: a pipe-written Matroska file has an unknown Segment size, no
// Segment Duration and no Cues. Design (owner-decided):
//
//   - an unknown Segment size means "to end of file";
//   - a missing Segment Duration is derived from the parsed frames
//     (max track end time);
//   - absent Cues fall back to the cluster scan.
//
// The corpus fixture avc_aac_nocues.mkv carries the same streams as
// avc_aac.mkv, so the two parses must agree on the track tables and on every
// frame byte; only the container metadata differs.

import (
	"bytes"
	"errors"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/kownip/vod/internal/ebml"
	"github.com/kownip/vod/internal/media"
)

// TestUnknownSegmentSizeRunsToEOF pins the layout rule: an all-ones Segment
// size resolves to the end of the file (Segment payload size), and a missing
// Cues SeekEntry is not a corruption.
func TestUnknownSegmentSizeRunsToEOF(t *testing.T) {
	data := corpusFile(t, "avc_aac_nocues.mkv")
	layout, err := GetFileLayout(data)
	if err != nil {
		t.Fatalf("GetFileLayout: %v", err)
	}
	wantSize := uint64(len(data)) - layout.positionReference
	if layout.segmentSize != wantSize {
		t.Errorf("segment size = %d, want %d (file %d, payload at %d)",
			layout.segmentSize, wantSize, len(data), layout.positionReference)
	}
	var ids []uint32
	for _, sp := range layout.positions {
		ids = append(ids, sp.id)
	}
	if len(ids) != 2 || ids[0] != IDInfo || ids[1] != IDTracks {
		t.Errorf("positions = %#x, want [Info Tracks] (no Cues)", ids)
	}

	// The partially known-size controls keep their exact size.
	known := corpusFile(t, "avc_aac.mkv")
	klayout, err := GetFileLayout(known)
	if err != nil {
		t.Fatalf("GetFileLayout(avc_aac.mkv): %v", err)
	}
	if klayout.segmentSize != uint64(len(known))-klayout.positionReference {
		t.Errorf("known-size segment: size %d, file %d", klayout.segmentSize, len(known))
	}
	if len(klayout.positions) != 3 {
		t.Errorf("known-size positions = %d, want 3 (Info/Tracks/Cues)", len(klayout.positions))
	}
}

// TestNoCuesMissingCuesSectionAlone: a missing Cues SeekEntry must not be
// required even when the Segment size and Duration are present.
func TestNoCuesMissingCuesSectionAlone(t *testing.T) {
	data := corpusFile(t, "avc_aac_nocues.mkv")
	layout, err := GetFileLayout(data)
	if err != nil {
		t.Fatal(err)
	}
	parts, err := metadataParts(data, layout, ^uint64(0))
	if err != nil {
		t.Fatalf("metadataParts: %v", err)
	}
	if parts[SectionCues] != nil {
		t.Errorf("Cues part = %d bytes, want nil", len(parts[SectionCues]))
	}
	md, err := parseMetadata(fullParams(), parts, sourceTags{})
	if err != nil {
		t.Fatalf("parseMetadata: %v", err)
	}
	if !md.durationUnknown {
		t.Error("missing Duration was not recorded as unknown")
	}
	if len(md.cues) != 0 {
		t.Errorf("cues = %d, want 0", len(md.cues))
	}
	if len(md.tracks) != 2 {
		t.Errorf("tracks = %d, want 2", len(md.tracks))
	}
}

// trackTablesEqual compares everything that describes the media (not the
// container): track metadata, aggregates and the frame table without offsets.
func trackTablesEqual(t *testing.T, got, want []media.Track) {
	t.Helper()
	if len(got) != len(want) {
		t.Fatalf("tracks = %d, want %d", len(got), len(want))
	}
	for i := range want {
		g, w := got[i], want[i]
		if g.Index != w.Index || g.MediaInfo.MediaType != w.MediaInfo.MediaType ||
			g.MediaInfo.CodecID != w.MediaInfo.CodecID || g.MediaInfo.TrackID != w.MediaInfo.TrackID ||
			g.MediaInfo.Timescale != w.MediaInfo.Timescale {
			t.Errorf("track %d identity: got %+v, want %+v", i, g.MediaInfo, w.MediaInfo)
		}
		if !bytes.Equal(g.MediaInfo.ExtraData, w.MediaInfo.ExtraData) {
			t.Errorf("track %d ExtraData differs (%d vs %d bytes)", i,
				len(g.MediaInfo.ExtraData), len(w.MediaInfo.ExtraData))
		}
		if (g.MediaInfo.Video == nil) != (w.MediaInfo.Video == nil) {
			t.Errorf("track %d Video presence differs", i)
		} else if g.MediaInfo.Video != nil {
			gv, wv := g.MediaInfo.Video, w.MediaInfo.Video
			if gv.Width != wv.Width || gv.Height != wv.Height ||
				gv.ColourTransfer != wv.ColourTransfer {
				t.Errorf("track %d Video = %+v, want %+v", i, *gv, *wv)
			}
		}
		if (g.MediaInfo.Audio == nil) != (w.MediaInfo.Audio == nil) {
			t.Errorf("track %d Audio presence differs", i)
		} else if g.MediaInfo.Audio != nil {
			ga, wa := g.MediaInfo.Audio, w.MediaInfo.Audio
			if ga.Channels != wa.Channels || ga.SampleRate != wa.SampleRate ||
				ga.BitsPerSample != wa.BitsPerSample {
				t.Errorf("track %d Audio = %+v, want %+v", i, *ga, *wa)
			}
		}
		if g.FrameCount != w.FrameCount || g.KeyFrameCount != w.KeyFrameCount ||
			g.TotalFramesSize != w.TotalFramesSize || g.TotalFramesDuration != w.TotalFramesDuration ||
			g.FirstFrameTimeOffset != w.FirstFrameTimeOffset {
			t.Errorf("track %d aggregates: got frames=%d keys=%d size=%d dur=%d first=%d, "+
				"want frames=%d keys=%d size=%d dur=%d first=%d", i,
				g.FrameCount, g.KeyFrameCount, g.TotalFramesSize, g.TotalFramesDuration, g.FirstFrameTimeOffset,
				w.FrameCount, w.KeyFrameCount, w.TotalFramesSize, w.TotalFramesDuration, w.FirstFrameTimeOffset)
		}
		if len(g.Frames) != len(w.Frames) {
			t.Fatalf("track %d frames = %d, want %d", i, len(g.Frames), len(w.Frames))
		}
		for j := range w.Frames {
			gf, wf := g.Frames[j], w.Frames[j]
			if gf.Size != wf.Size || gf.Duration != wf.Duration ||
				gf.KeyFrame != wf.KeyFrame || gf.PTSDelay != wf.PTSDelay {
				t.Fatalf("track %d frame %d: got %+v, want %+v", i, j, gf, wf)
			}
		}
	}
}

// TestNoCuesParsesLikeKnownCues is the G6 equivalence proof: the same streams
// in a pipe-written container and in a normal one produce the same track
// tables, the same frame table (offset aside) and the same frame bytes.
func TestNoCuesParsesLikeKnownCues(t *testing.T) {
	noCues := corpusFile(t, "avc_aac_nocues.mkv")
	normal := corpusFile(t, "avc_aac.mkv")

	gotTracks, gotMD, err := ParseAll(noCues, fullParams())
	if err != nil {
		t.Fatalf("ParseAll(avc_aac_nocues.mkv): %v", err)
	}
	wantTracks, wantMD, err := ParseAll(normal, fullParams())
	if err != nil {
		t.Fatalf("ParseAll(avc_aac.mkv): %v", err)
	}
	trackTablesEqual(t, gotTracks, wantTracks)

	// Every frame's bytes are identical, which is the byte-level proof that
	// the fallback window scanned the right clusters.
	for i := range wantTracks {
		g, w := gotTracks[i], wantTracks[i]
		for j := range w.Frames {
			gf, wf := g.Frames[j], w.Frames[j]
			gbytes := noCues[gf.Offset : gf.Offset+uint64(gf.Size)]
			wbytes := normal[wf.Offset : wf.Offset+uint64(wf.Size)]
			if !bytes.Equal(gbytes, wbytes) {
				t.Fatalf("track %d frame %d bytes differ", i, j)
			}
		}
	}

	// The derived duration is the max track end time, within a frame of the
	// normal file's Info Duration.
	var maxEnd uint64
	for i, tr := range gotTracks {
		end := tr.FirstFrameTimeOffset + tr.TotalFramesDuration
		if end > maxEnd {
			maxEnd = end
		}
		_ = i
	}
	if gotMD.duration != maxEnd {
		t.Errorf("metadata duration = %d, want %d (max track end)", gotMD.duration, maxEnd)
	}
	normalMS := float64(wantMD.duration) * 1000 / float64(wantMD.timescale)
	gotMS := float64(gotMD.duration) * 1000 / float64(gotMD.timescale)
	if diff := gotMS - normalMS; diff < -100 || diff > 100 {
		t.Errorf("derived duration %.1f ms, normal MKV %.1f ms (diff %.1f)", gotMS, normalMS, diff)
	}
	if gotTracks[0].MediaInfo.DurationMillis != uint32(gotMS+0.5) {
		t.Errorf("track duration_ms = %d, want %d", gotTracks[0].MediaInfo.DurationMillis, uint32(gotMS+0.5))
	}
}

// TestNoCuesDurationDerivedFromFrames pins the derivation itself: every track
// shares the max track end (the normal MKV's rule), and the sum of frame
// durations plus the first timecode is that end.
func TestNoCuesDurationDerivedFromFrames(t *testing.T) {
	data := corpusFile(t, "avc_aac_nocues.mkv")
	tracks, md, err := ParseAll(data, fullParams())
	if err != nil {
		t.Fatal(err)
	}
	if md.duration == 0 {
		t.Fatal("derived duration is zero")
	}
	for i, tr := range tracks {
		var total uint64
		for _, f := range tr.Frames {
			total += uint64(f.Duration)
		}
		if total != tr.TotalFramesDuration {
			t.Errorf("track %d frame durations sum %d, aggregate %d", i, total, tr.TotalFramesDuration)
		}
		if tr.MediaInfo.Duration != md.duration || tr.MediaInfo.FullDuration != md.duration {
			t.Errorf("track %d duration = %d/%d, want %d (shared)",
				i, tr.MediaInfo.Duration, tr.MediaInfo.FullDuration, md.duration)
		}
		if want := uint32(media.RescaleTime(md.duration, md.timescale, 1000)); tr.MediaInfo.DurationMillis != want {
			t.Errorf("track %d duration_ms = %d, want %d", i, tr.MediaInfo.DurationMillis, want)
		}
	}
}

// TestNoCuesTruncatedAndGarbled is the fuzz-ish safety net: truncation at
// fixed points and single-byte corruption must never panic or hang and must
// fail in the documented class.
//
// A cut inside the media is NOT an error for an unknown-size Segment: the
// Segment runs to EOF by definition, so the prefix is a shorter but coherent
// stream and parses (measured: cuts at 1%..99% yield 8..915 frames, all
// complete blocks before the cut). Cuts inside Info/Tracks fail; every
// failure is ErrBadData/ErrBadRequest class, never a panic or a hang.
func TestNoCuesTruncatedAndGarbled(t *testing.T) {
	data := corpusFile(t, "avc_aac_nocues.mkv")
	check := func(label string, buf []byte) {
		t.Helper()
		done := make(chan struct{})
		var err error
		go func() {
			defer close(done)
			_, _, err = ParseAll(buf, fullParams())
		}()
		select {
		case <-done:
		case <-time.After(10 * time.Second):
			t.Fatalf("%s: ParseAll did not return (hang)", label)
		}
		if err == nil {
			return
		}
		if !errors.Is(err, ErrBadData) && !errors.Is(err, ErrBadRequest) &&
			!errors.Is(err, ebml.ErrBadData) {
			t.Fatalf("%s: undocumented error class: %v", label, err)
		}
		if strings.Contains(err.Error(), "segment size is unknown") {
			t.Fatalf("%s: unknown Segment size is still rejected: %v", label, err)
		}
	}

	// Truncations: before the metadata, inside it, inside the clusters.
	for _, frac := range []int{1, 10, 25, 50, 75, 90, 99} {
		n := len(data) * frac / 100
		check("truncated at "+strconv.Itoa(frac)+"%", append([]byte(nil), data[:n]...))
	}
	// Single-byte corruptions at structurally interesting points.
	for _, off := range []int{0x00, 0x04, 0x2f, 0x34, 0x73, 0xa1, 0xda, 0xe6, 0x120, 0x1fb, 0x293, 0x300, len(data) - 1} {
		buf := append([]byte(nil), data...)
		buf[off] ^= 0xff
		check("flip at "+strconv.Itoa(off), buf)
	}
}

// TestNoCuesReadMetadataNeedsFileSize pins the plumbing: with the file size
// set, a 64 KiB head serves both metadata sections.
func TestNoCuesReadMetadataNeedsFileSize(t *testing.T) {
	data := corpusFile(t, "avc_aac_nocues.mkv")
	head := data[:65536]
	mr, err := InitMetadataReader(head, ^uint64(0))
	if err != nil {
		t.Fatal(err)
	}
	mr.SetFileSize(int64(len(data)))
	parts, _, err := mr.ReadMetadata(0, head)
	if err != nil {
		t.Fatalf("ReadMetadata: %v", err)
	}
	if parts[SectionInfo] == nil || parts[SectionTracks] == nil {
		t.Fatalf("parts not served: info=%d tracks=%d cues=%d",
			len(parts[SectionInfo]), len(parts[SectionTracks]), len(parts[SectionCues]))
	}
}
