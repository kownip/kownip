package mp4

import (
	"bytes"
	"encoding/binary"
	"testing"

	"github.com/kownip/vod/internal/media"
)

// walkBoxes calls fn for every box in b (recursing into containers) and fails
// if any declared size is impossible or the children do not exactly fill their
// parent. This is the assertion that catches a size/writer disagreement: the
// next box then starts inside the previous one and the walk desynchronises.
func walkBoxes(t *testing.T, b []byte, depth int, fn func(typ string, size int)) {
	t.Helper()
	o := 0
	for o < len(b) {
		if o+8 > len(b) {
			t.Fatalf("depth %d: %d trailing bytes at offset %d", depth, len(b)-o, o)
		}
		size := int(binary.BigEndian.Uint32(b[o:]))
		typ := string(b[o+4 : o+8])
		if size < 8 || o+size > len(b) {
			t.Fatalf("depth %d: box %q at %d has size %d (parent %d)", depth, typ, o, size, len(b))
		}
		if fn != nil {
			fn(typ, size)
		}
		switch typ {
		case "moov", "trak", "mdia", "minf", "stbl", "mvex", "udta":
			walkBoxes(t, b[o+8:o+size], depth+1, fn)
		}
		o += size
	}
	if o != len(b) {
		t.Fatalf("depth %d: boxes end at %d, parent is %d", depth, o, len(b))
	}
}

// TestFLACSampleEntryHasDFLa pins A4: the fLaC sample entry must carry a real
// dfLa box (version/flags + metadata blocks), with the entry and box sizes
// agreeing. Before the fix the writer returned before emitting anything and
// the whole init failed with "synthesised stsd length 52 differs from
// allocated 102".
func TestFLACSampleEntryHasDFLa(t *testing.T) {
	// Matroska A_FLAC CodecPrivate: "fLaC" + STREAMINFO metadata block.
	extra := append([]byte("fLaC"), 0x80, 0x00, 0x00, 0x22)
	extra = append(extra, make([]byte, 34)...)
	track := media.Track{MediaInfo: media.MediaInfo{
		MediaType: media.MediaTypeAudio,
		CodecID:   media.CodecFLAC,
		Format:    fmtFLAC,
		Timescale: 48000,
		Audio:     &media.AudioInfo{Channels: 2, SampleRate: 48000, BitsPerSample: 16},
		ExtraData: extra,
	}}

	got, err := BuildInitSegment(InitSegmentParams{
		Tracks:         []media.Track{track},
		Version:        1,
		DurationMillis: 60000,
		Mode:           InitModeHLSFMP4,
	})
	if err != nil {
		t.Fatalf("BuildInitSegment: %v", err)
	}
	walkBoxes(t, got, 0, nil)

	si := bytes.Index(got, []byte("stsd"))
	if si < 0 {
		t.Fatal("no stsd")
	}
	entries := parseStsdEntries(t, got[si-4:])
	if len(entries) != 1 {
		t.Fatalf("%d entries, want 1", len(entries))
	}
	e := entries[0]
	if format := string(e[4:8]); format != "fLaC" {
		t.Fatalf("entry format %q, want fLaC", format)
	}
	// The child box starts after the 36-byte audio entry body.
	child := e[36:]
	if len(child) < 8 {
		t.Fatalf("entry has no child box (len %d)", len(e))
	}
	if name := string(child[4:8]); name != "dfLa" {
		t.Fatalf("child box %q, want dfLa", name)
	}
	if size := int(binary.BigEndian.Uint32(child)); size != 8+4+38 {
		t.Fatalf("dfLa size %d, want %d", size, 8+4+38)
	}
	if vf := child[8:12]; !bytes.Equal(vf, []byte{0, 0, 0, 0}) {
		t.Fatalf("dfLa version/flags %x, want zero", vf)
	}
	// The "fLaC" stream marker must not be duplicated inside dfLa.
	if bytes.Equal(child[12:16], []byte("fLaC")) {
		t.Fatal("dfLa payload still starts with the fLaC stream marker")
	}
	if !bytes.Equal(child[12:16], []byte{0x80, 0x00, 0x00, 0x22}) {
		t.Fatalf("dfLa payload starts %x, want the STREAMINFO block header", child[12:16])
	}
}

// TestLongDurationInitBoxesWalk pins A6: a track whose duration exceeds
// 0xffffffff selects the 64-bit tkhd, which declares 100 bytes but writes 104.
// The walk desynchronises on the old constant; with the fix every box is
// well-formed and tkhd is 104 bytes.
func TestLongDurationInitBoxesWalk(t *testing.T) {
	_, tracks := parseTracks(t, "avc_aac.mp4")
	tracks = rescaledAll(tracks)
	var video media.Track
	for _, tr := range tracks {
		if tr.MediaInfo.MediaType == media.MediaTypeVideo {
			video = tr
			break
		}
	}
	if video.MediaInfo.Timescale == 0 {
		t.Fatal("no video track")
	}
	// 50,000,000 ms at 90 kHz is 4.5e9 ticks, above 0xffffffff.
	const durMs = 50_000_000
	if durMs*(uint64(video.MediaInfo.Timescale)/1000) <= 0xffffffff {
		t.Fatalf("test would not take the 64-bit path (timescale %d)", video.MediaInfo.Timescale)
	}

	got, err := BuildInitSegment(InitSegmentParams{
		Tracks:         []media.Track{video},
		Version:        1,
		DurationMillis: durMs,
		Mode:           InitModeDASH,
	})
	if err != nil {
		t.Fatalf("BuildInitSegment: %v", err)
	}

	tkhd := 0
	walkBoxes(t, got, 0, func(typ string, size int) {
		if typ == "tkhd" {
			tkhd = size
		}
	})
	if tkhd != 104 {
		t.Fatalf("tkhd size %d, want 104 (64-bit variant)", tkhd)
	}
	if !bytes.Contains(got, []byte("tkhd")) {
		t.Fatal("no tkhd written")
	}
	// The 64-bit markers: mvhd/tkhd/mdhd version 1.
	if n := bytes.Count(got, []byte{1, 0, 0, 0}); n < 3 {
		t.Fatalf("only %d version-1 atoms, want at least 3 (mvhd/tkhd/mdhd)", n)
	}
}

// TestInitSizeArithmetic is a cheap invariant across the fixtures: the
// analytic size pass and the writer must agree for every track set, including
// the FLAC and 64-bit paths.
func TestInitSizeArithmetic(t *testing.T) {
	for _, fx := range []string{"avc_aac.mp4", "hevc_aac.mp4", "avc_ac3.mp4"} {
		_, tracks := parseTracks(t, fx)
		tracks = rescaledAll(tracks)
		for i := range tracks {
			tracks[i].RawStsd = nil
		}
		got, err := BuildInitSegment(InitSegmentParams{
			Tracks:         tracks,
			Version:        1,
			DurationMillis: 12000,
			Mode:           InitModeDASH,
		})
		if err != nil {
			t.Fatalf("%s: %v", fx, err)
		}
		walkBoxes(t, got, 0, nil)
	}
}
