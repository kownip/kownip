package mp4

import (
	"bytes"
	"compress/zlib"
	"encoding/binary"
	"errors"
	"path/filepath"
	"testing"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/testutil"
)

// TestFragmentedRejected: there is no moof reader anywhere in the reference
// parser (CONTEXT.md section 2.3), so fragmented input must be detected and
// rejected, not misparsed. Renaming the seed's mdat to moof yields a file
// whose tables are intact but whose samples live in a "moof".
func TestFragmentedRejected(t *testing.T) {
	data := parseFixture(t, "avc_aac.mp4")
	frag := append([]byte(nil), data...)
	if string(frag[44:48]) != "mdat" {
		t.Fatalf("seed layout changed: expected mdat at 40, got %q", frag[44:48])
	}
	copy(frag[44:48], "moof")
	if _, err := ParseFile(frag, ParseOptions{}); !errors.Is(err, ErrFragmented) {
		t.Fatalf("expected ErrFragmented, got %v", err)
	}
}

// TestTruncatedMoovRejected: the mutant set covers this (TRUNCATED_MOOV); this
// is the direct, self-contained form — a moov whose declared size runs past
// EOF is VOD_BAD_DATA (404 class), never a partial table.
func TestTruncatedMoovRejected(t *testing.T) {
	data := parseFixture(t, "avc_aac.mp4")
	for _, cut := range []int{100, 1} {
		trunc := data[:len(data)-cut]
		if _, err := ParseFile(trunc, ParseOptions{}); !errors.Is(err, ErrBadData) {
			t.Fatalf("cut=%d: expected ErrBadData, got %v", cut, err)
		}
	}
}

// TestUnrecognizedRejected: identification must miss cleanly
// (VOD_NOT_FOUND -> media.ErrNotThisFormat) so the caller can try the next
// demuxer (ngx_http_vod_identify_format).
func TestUnrecognizedRejected(t *testing.T) {
	d := Demuxer{}
	if _, err := d.InitMetadataReader(bytes.Repeat([]byte("x"), 0x5000), 0); !errors.Is(err, media.ErrNotThisFormat) {
		t.Fatalf("expected ErrNotThisFormat, got %v", err)
	}
	if _, err := ParseFile(bytes.Repeat([]byte("x"), 0x5000), ParseOptions{}); !errors.Is(err, media.ErrNotThisFormat) {
		t.Fatalf("expected ErrNotThisFormat, got %v", err)
	}
}

// elstEntry is one v0 edit-list entry (duration, time, rate=1.0).
// spliceElst replaces the trakIndex-th trak's elst box with one built from
// entries, bumping the edts/trak/moov sizes. It assumes 32-bit box sizes and
// (like the seed) moov as the last top-level box, and fails the test
// otherwise instead of guessing.
func spliceElst(t *testing.T, data []byte, trakIndex int, entries [][2]int32) []byte {
	t.Helper()
	scan := func(buf []byte, base int) []struct {
		name      string
		start, sz int
	} {
		var out []struct {
			name      string
			start, sz int
		}
		pos := base
		for pos+8 <= base+len(buf) {
			sz := int(binary.BigEndian.Uint32(buf[pos-base : pos-base+4]))
			if sz < 8 {
				t.Fatalf("bad box size %d at %d", sz, pos)
			}
			out = append(out, struct {
				name      string
				start, sz int
			}{string(buf[pos-base+4 : pos-base+8]), pos, sz})
			pos += sz
		}
		return out
	}
	var moovStart, moovSize int
	for _, b := range scan(data, 0) {
		if b.name == "moov" {
			moovStart, moovSize = b.start, b.sz
		}
	}
	if moovSize == 0 {
		t.Fatalf("no moov")
	}
	if moovStart+moovSize != len(data) {
		t.Fatalf("test assumes moov is the last box")
	}
	moovPayload := data[moovStart+8 : moovStart+moovSize]
	var traks []struct {
		name      string
		start, sz int
	}
	for _, b := range scan(moovPayload, moovStart+8) {
		if b.name == "trak" {
			traks = append(traks, b)
		}
	}
	if trakIndex >= len(traks) {
		t.Fatalf("only %d traks", len(traks))
	}
	trakPayload := data[traks[trakIndex].start+8 : traks[trakIndex].start+traks[trakIndex].sz]
	var edtsStart, edtsSize int
	for _, b := range scan(trakPayload, traks[trakIndex].start+8) {
		if b.name == "edts" {
			edtsStart, edtsSize = b.start, b.sz
		}
	}
	if edtsSize == 0 {
		t.Fatalf("no edts in trak %d", trakIndex)
	}
	edtsPayload := data[edtsStart+8 : edtsStart+edtsSize]
	var elstStart, elstSize int
	for _, b := range scan(edtsPayload, edtsStart+8) {
		if b.name == "elst" {
			elstStart, elstSize = b.start, b.sz
		}
	}
	if elstSize == 0 {
		t.Fatalf("no elst in trak %d", trakIndex)
	}

	payload := []byte{0, 0, 0, 0}
	nb := make([]byte, 4)
	binary.BigEndian.PutUint32(nb, uint32(len(entries)))
	payload = append(payload, nb...)
	for _, e := range entries {
		eb := make([]byte, 12)
		binary.BigEndian.PutUint32(eb[0:4], uint32(e[0]))
		binary.BigEndian.PutUint32(eb[4:8], uint32(e[1]))
		binary.BigEndian.PutUint32(eb[8:12], 0x00010000)
		payload = append(payload, eb...)
	}
	newBox := make([]byte, 8+len(payload))
	binary.BigEndian.PutUint32(newBox[:4], uint32(len(newBox)))
	copy(newBox[4:8], "elst")
	copy(newBox[8:], payload)

	out := append([]byte(nil), data[:elstStart]...)
	out = append(out, newBox...)
	out = append(out, data[elstStart+elstSize:]...)
	delta := len(newBox) - elstSize
	for _, at := range []int{moovStart, traks[trakIndex].start, edtsStart} {
		sz := int(binary.BigEndian.Uint32(out[at : at+4]))
		binary.BigEndian.PutUint32(out[at:at+4], uint32(sz+delta))
	}
	return out
}

func mustChildren(t *testing.T, buf []byte) []atomInfo {
	t.Helper()
	out, err := childAtoms(buf)
	if err != nil {
		t.Fatalf("childAtoms: %v", err)
	}
	return out
}

// TestElstFailClosed pins deviation D4 (PLAN.md section 13.2): the reference
// fails OPEN on >2 entries / bad 2-entry / negative time
// (mp4_parser.c:417-468 logs yet returns VOD_OK); we fail closed.
func TestElstFailClosed(t *testing.T) {
	data := parseFixture(t, "avc_aac.mp4")
	cases := []struct {
		name    string
		entries [][2]int32
	}{
		{"three entries", [][2]int32{{100, -1}, {100, 0}, {100, 0}}},
		{"bad two-entry (first not empty)", [][2]int32{{100, 0}, {100, 5}}},
		{"negative non-empty time", [][2]int32{{100, -5}}},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			mut := spliceElst(t, data, 1, tc.entries)
			_, err := ParseFile(mut, ParseOptions{})
			if !errors.Is(err, ErrBadData) {
				t.Fatalf("expected ErrBadData (D4 fail-closed), got %v", err)
			}
			t.Logf("rejected: %v", err)
		})
	}
	t.Run("valid empty-edit pair accepted", func(t *testing.T) {
		mut := spliceElst(t, data, 1, [][2]int32{{100, -1}, {100, 0}})
		tracks, err := ParseFile(mut, ParseOptions{})
		if err != nil {
			t.Fatalf("valid elst rejected: %v", err)
		}
		if len(tracks.Tracks) != 2 {
			t.Fatalf("got %d tracks", len(tracks.Tracks))
		}
	})
}

// TestAbsentStssAllKey pins deviation D5: with no stss box every sample is a
// key frame (ISO 14496-12; ffprobe and the goldens agree). The reference
// instead leaves every frame non-key (mp4_parser.c:1914-1922 clears then
// returns early) — measured on the live reference serving avc_aac_allkey.mp4,
// whose segment truns carry flags 0x01010000 (non-sync) on all video samples.
func TestAbsentStssAllKey(t *testing.T) {
	data := parseFixture(t, "avc_aac_allkey.mp4")
	// Sanity: the seed really has no video stss (audio never has one).
	var sawVideoStss bool
	for _, top := range mustChildren(t, data) {
		if top.name != "moov" {
			continue
		}
		for _, c := range mustChildren(t, top.payload) {
			if c.name != "trak" {
				continue
			}
			tr, err := collectTrakAtoms(c.payload)
			if err != nil {
				t.Fatalf("collect: %v", err)
			}
			if tr.stss.present() {
				sawVideoStss = true
			}
		}
	}
	if sawVideoStss {
		t.Fatalf("seed gained a video stss; test premise gone")
	}
	tracks, err := ParseFile(data, ParseOptions{})
	if err != nil {
		t.Fatalf("ParseFile: %v", err)
	}
	for _, tr := range tracks.Tracks {
		if tr.KeyFrameCount != tr.FrameCount {
			t.Fatalf("type %d: key %d != frames %d", tr.MediaInfo.MediaType, tr.KeyFrameCount, tr.FrameCount)
		}
		for i, f := range tr.Frames {
			if f.KeyFrame != 1 {
				t.Fatalf("type %d frame %d: key=%d, want 1", tr.MediaInfo.MediaType, i, f.KeyFrame)
			}
		}
	}
}

// TestCmovInflate round-trips uncompressMoov synthetically: a cmov box
// wrapping zlib(compressed full moov box) must inflate and re-find moov.
func TestCmovInflate(t *testing.T) {
	data := parseFixture(t, "avc_aac.mp4")
	// The seed is non-faststart (moov last); locate it via mdat's declared
	// size, the same jump the probe loop makes.
	mdatSize := int(binary.BigEndian.Uint32(data[40:44]))
	moovStart := 40 + mdatSize
	moovBox := data[moovStart:]
	if string(moovBox[4:8]) != "moov" {
		t.Fatalf("seed layout changed")
	}
	var comp bytes.Buffer
	w := zlib.NewWriter(&comp)
	if _, err := w.Write(moovBox); err != nil {
		t.Fatal(err)
	}
	w.Close()
	cmvd := make([]byte, 4+comp.Len())
	binary.BigEndian.PutUint32(cmvd[:4], uint32(len(moovBox)))
	copy(cmvd[4:], comp.Bytes())
	mkbox := func(name string, payload []byte) []byte {
		b := make([]byte, 8+len(payload))
		binary.BigEndian.PutUint32(b[:4], uint32(len(b)))
		copy(b[4:8], name)
		copy(b[8:], payload)
		return b
	}
	cmovPayload := append(mkbox("dcom", []byte("zlib")), mkbox("cmvd", cmvd)...)
	// uncompressMoov takes the moov BOX PAYLOAD; feed a payload holding cmov.
	uncomp, off, size, err := uncompressMoov(append(mkbox("cmov", cmovPayload), mkbox("trak", []byte{0})...), maxMoovSizeDefault)
	if err != nil {
		t.Fatalf("uncompressMoov: %v", err)
	}
	if string(uncomp[off+4:off+8]) != "mvhd" || int(size) != len(moovBox)-8 {
		t.Fatalf("re-find failed: off=%d size=%d head=%q", off, size, uncomp[off:off+8])
	}
	if !bytes.Equal(uncomp[off:off+int64(size)], moovBox[8:]) {
		t.Fatalf("round-trip bytes differ")
	}
}

// parseWithRange drives the Demuxer interface with an explicit range and
// alignment switch (ParseFile is full-file, no alignment rewrite to observe).
func parseWithRange(t *testing.T, data []byte, rng *media.Range, align bool) media.TrackArray {
	t.Helper()
	d := Demuxer{}
	n := 64 << 10
	if len(data) < n {
		n = len(data)
	}
	mr, err := d.InitMetadataReader(data[:n], 0)
	if err != nil {
		t.Fatalf("init: %v", err)
	}
	var (
		parts  [][]byte
		offset uint64
		buf    = data[:n]
	)
	for i := 0; i < 8; i++ {
		var req media.ReadRequest
		parts, req, err = mr.ReadMetadata(offset, buf)
		if err == nil {
			break
		}
		if err != media.ErrAgain {
			t.Fatalf("metadata: %v", err)
		}
		offset = req.Offset
		end := offset + 256<<10
		if end > uint64(len(data)) {
			end = uint64(len(data))
		}
		buf = data[offset:end]
	}
	if err != nil {
		t.Fatalf("metadata: %v", err)
	}
	params := media.ParseParams{
		Range:         rng,
		ClipTo:        media.UnboundedClipTo,
		MaxFrameCount: maxFrameCountDefault,
		MaxFramesSize: 1 << 60,
		ParseType:     DefaultParseType,
		CodecsMask:    ^uint64(0),
	}
	base, err := d.ParseMetadata(params, parts)
	if err != nil {
		t.Fatalf("ParseMetadata: %v", err)
	}
	tracks, _, err := d.ReadFrames(params, base, segConf{align: align}, nullCache{}, nil)
	if err != nil {
		t.Fatalf("ReadFrames: %v", err)
	}
	return tracks
}

// TestAlignRewritesAudioRange: with key-frame alignment the first video
// track's stts walk jumps to the first key frame AFTER the window start and
// rewrites the range, so audio starts on the same video key frame
// (mp4_parser.c:875-919,1119-1134). Start 4510ms lands mid-GOP (frames are
// 512/15360s, keys every 30 frames = 1000ms); both tracks must snap forward
// to the 5000ms key frame.
func TestAlignRewritesAudioRange(t *testing.T) {
	data := parseFixture(t, "avc_aac.mp4")
	rng := &media.Range{Start: 4510, End: 8000, Timescale: 1000}
	tracks := parseWithRange(t, data, rng, true)
	if len(tracks.Tracks) != 2 {
		t.Fatalf("got %d tracks", len(tracks.Tracks))
	}
	video, audio := tracks.Tracks[0], tracks.Tracks[1]
	if video.MediaInfo.MediaType != media.MediaTypeVideo {
		t.Fatalf("first track is not video")
	}
	if len(video.Frames) == 0 || len(audio.Frames) == 0 {
		t.Fatalf("empty window: video=%d audio=%d", len(video.Frames), len(audio.Frames))
	}
	if video.Frames[0].KeyFrame != 1 {
		t.Fatalf("aligned video window does not start on a key frame")
	}
	// 5000ms in video timescale 15360 (*5 = 76800). Audio samples are 1024
	// ticks, and 5000ms = 240000 is not on that grid, so the walk takes the
	// ceiling sample (vod_div_ceil, mp4_parser.c:869): 235*1024 = 240640.
	if video.FirstFrameTimeOffset != 76800 {
		t.Fatalf("video first offset %d, want 76800 (5000ms)", video.FirstFrameTimeOffset)
	}
	if audio.FirstFrameTimeOffset != 240640 {
		t.Fatalf("audio first offset %d, want 240640 (ceil of 5000ms)", audio.FirstFrameTimeOffset)
	}
	vms := media.TicksToMilliseconds(video.FirstFrameTimeOffset, video.MediaInfo.Timescale)
	ams := media.TicksToMilliseconds(audio.FirstFrameTimeOffset, audio.MediaInfo.Timescale)
	if ams < vms || ams-vms > 21 { // within one audio frame (1024/48000s)
		t.Fatalf("tracks misaligned: video %dms vs audio %dms", vms, ams)
	}
}

// TestRangedWindowNoAlign exercises firstFrame > 0 through every table walk
// (ctts skip, multi-entry stsc skip, stsz first-chunk offsets, stco chunk
// path) on hevc_aac.mp4, whose video stsc has 2 entries. Window
// [1000,4000)ms, no alignment: video samples [30,120), audio [47,188).
func TestRangedWindowNoAlign(t *testing.T) {
	data := parseFixture(t, "hevc_aac.mp4")
	golden := testutil.LoadGolden(t, filepath.Join("testdata", "frames", "hevc_aac.mp4.json"))
	tracks := parseWithRange(t, data, &media.Range{Start: 1000, End: 4000, Timescale: 1000}, false)
	if len(tracks.Tracks) != 2 {
		t.Fatalf("got %d tracks", len(tracks.Tracks))
	}
	type window struct {
		lo, hi int
	}
	for i, w := range []window{{30, 120}, {47, 188}} {
		want := golden.Tracks[i]
		sub := want
		sub.Frames = want.Frames[w.lo:w.hi]
		sub.PacketCount = uint32(w.hi - w.lo)
		sub.KeyFrames = 0
		for _, f := range sub.Frames {
			sub.KeyFrames += f.Key
		}
		testutil.CompareTrack(t, "hevc ranged track", tracks.Tracks[i].Frames, &sub, testutil.CompareOptions{})
	}
}

// TestZeroDurationStts: a zero sample duration can never divide (the skip
// loops walk off the end first, in the C as here); a window past the table
// yields an empty, successful window — not an error, matching the C's
// zero-the-range path.
func TestZeroDurationStts(t *testing.T) {
	payload := make([]byte, 16)
	binary.BigEndian.PutUint32(payload[4:8], 1)
	binary.BigEndian.PutUint32(payload[8:12], 5)
	a := atomInfo{name: "stts", payload: payload}
	c := &framesCtx{
		info:          &media.MediaInfo{Timescale: 15360},
		maxFrameCount: maxFrameCountDefault,
		maxFramesSize: 1 << 60,
		clipToMs:      media.UnboundedClipTo,
		rng:           media.Range{Start: 1000, End: 2000, Timescale: 1000},
	}
	if err := parseStts(a, c); err != nil {
		t.Fatalf("got %v", err)
	}
	if len(c.frames) != 0 {
		t.Fatalf("got %d frames", len(c.frames))
	}
}

// sizes, size 0 to EOF, size < header (both modes), overflow in best-effort
// (callback still fires) vs validating (error) modes.
// TestBoxWalker covers the walker modes (mp4_parser_base.c:5-97): 64-bit
// sizes, size 0 to EOF, size < header (both modes), overflow in best-effort
// (callback still fires) vs validating (error) modes.
func TestBoxWalker(t *testing.T) {
	mkbox := func(name string, payload []byte) []byte {
		b := make([]byte, 8+len(payload))
		binary.BigEndian.PutUint32(b[:4], uint32(len(b)))
		copy(b[4:8], name)
		copy(b[8:], payload)
		return b
	}
	t.Run("64-bit size", func(t *testing.T) {
		b := make([]byte, 16+8)
		binary.BigEndian.PutUint32(b[:4], 1)
		copy(b[4:8], "mdat")
		binary.BigEndian.PutUint64(b[8:16], 24)
		var got []atomInfo
		if err := walkAtoms(b, true, func(a atomInfo) error { got = append(got, a); return nil }); err != nil {
			t.Fatal(err)
		}
		if len(got) != 1 || got[0].hdrSize != 16 || len(got[0].payload) != 8 {
			t.Fatalf("%+v", got)
		}
	})
	t.Run("size 0 to EOF", func(t *testing.T) {
		b := append(mkbox("ftyp", make([]byte, 24)), 0, 0, 0, 0, 'm', 'd', 'a', 't', 1, 2, 3)
		var names []string
		if err := walkAtoms(b, false, func(a atomInfo) error { names = append(names, a.name); return nil }); err != nil {
			t.Fatal(err)
		}
		if len(names) != 2 || names[1] != "mdat" {
			t.Fatalf("%v", names)
		}
	})
	t.Run("size less than header", func(t *testing.T) {
		b := []byte{0, 0, 0, 7, 'm', 'o', 'o', 'v'}
		if err := walkAtoms(b, true, func(a atomInfo) error { return nil }); !errors.Is(err, ErrBadData) {
			t.Fatalf("validate: got %v", err)
		}
		if err := walkAtoms(b, false, func(a atomInfo) error { return nil }); !errors.Is(err, ErrBadData) {
			t.Fatalf("best-effort: got %v", err)
		}
	})
	t.Run("overflow calls back then differs by mode", func(t *testing.T) {
		b := []byte{0, 0, 0, 100, 'f', 't', 'y', 'p'}
		fired := false
		if err := walkAtoms(b, false, func(a atomInfo) error { fired = true; return nil }); err != nil {
			t.Fatalf("best-effort: got %v", err)
		}
		if !fired {
			t.Fatalf("best-effort: callback did not fire")
		}
		if err := walkAtoms(b, true, func(a atomInfo) error { return nil }); !errors.Is(err, ErrBadData) {
			t.Fatalf("validate: got %v", err)
		}
	})
}

// TestStz2Field4Rejected mirrors the reference's unimplemented 4-bit stz2
// (mp4_parser.c:1890-1891 "TODO: implement this" falls into BAD_DATA).
func TestStz2Field4Rejected(t *testing.T) {
	payload := make([]byte, 12)
	payload[11] = 4 // field_size
	binary.BigEndian.PutUint32(payload[8:12], 10)
	c := &framesCtx{maxFrameCount: maxFrameCountDefault, maxFramesSize: 1 << 60}
	if err := parseStsz("stz2", atomInfo{name: "stz2", payload: payload}, c); !errors.Is(err, ErrBadData) {
		t.Fatalf("got %v", err)
	}
}

// TestFrameOffsetsAreFileOffsets: Frame.Offset must be a real file offset
// (MP4), unlike the MKV reader's buffer pointers — every frame must land
// inside the file. (Golden offset-exactness arrives via the byte-differential
// writer workstream; bounds here.)
func TestFrameOffsetsAreFileOffsets(t *testing.T) {
	data := parseFixture(t, "avc_aac.mp4")
	tracks, err := ParseFile(data, ParseOptions{})
	if err != nil {
		t.Fatal(err)
	}
	for _, tr := range tracks.Tracks {
		for i, f := range tr.Frames {
			if f.Offset == 0 && f.Size != 0 {
				t.Fatalf("track %d frame %d: zero offset", tr.Index, i)
			}
			if f.Offset+uint64(f.Size) > uint64(len(data)) {
				t.Fatalf("track %d frame %d: [%d,%d) outside file (%d)",
					tr.Index, i, f.Offset, f.Offset+uint64(f.Size), len(data))
			}
		}
	}
}

// TestGoldenFilesExist pins the fixture list: every owned golden must load
// and declare ffprobe provenance (PLAN.md section 13.1).
func TestGoldenFilesExist(t *testing.T) {
	for _, fixture := range goldenFixtures {
		g := testutil.LoadGolden(t, filepath.Join("testdata", "frames", fixture+".json"))
		if len(g.Tracks) == 0 {
			t.Fatalf("%s: no tracks", fixture)
		}
	}
}

// TestInterfaceSeats checks the Demuxer honours its frozen contract:
// identification miss, metadata arity, and metadata type checks.
func TestInterfaceSeats(t *testing.T) {
	var d Demuxer
	if id := d.ID(); id != media.FormatIDMP4 {
		t.Fatalf("ID=%d", id)
	}
	if _, err := d.ParseMetadata(media.ParseParams{}, [][]byte{[]byte{}}); !errors.Is(err, ErrBadData) {
		t.Fatalf("arity: got %v", err)
	}
	if _, _, err := d.ReadFrames(media.ParseParams{}, nil, segConf{}, nullCache{}, nil); err == nil {
		t.Fatalf("nil metadata accepted")
	}
}
