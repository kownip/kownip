package subtitles

// Task B4b: Matroska PGS blocks -> a standard .sup stream. A block carries the
// display set's segments as type(1)+size(2)+payload with no PG header and no
// timestamp (both live in the Matroska block), so the rebuild prefixes every
// segment with "PG", the block's PTS in 90 kHz ticks, DTS 0 and the segment's
// type and size.

import (
	"bytes"
	"encoding/binary"
	"math"
	"testing"
)

// pgsRecord is one parsed record of a .sup body.
type pgsRecord struct {
	pts  uint32
	dts  uint32
	typ  byte
	data []byte
}

// parsePGS splits body into records; the tests use it instead of a tool.
func parsePGS(t *testing.T, body []byte) []pgsRecord {
	t.Helper()
	var out []pgsRecord
	for off := 0; off < len(body); {
		if len(body)-off < 13 {
			t.Fatalf("record %d at %d: %d trailing bytes", len(out), off, len(body)-off)
		}
		if !bytes.Equal(body[off:off+2], []byte("PG")) {
			t.Fatalf("record %d at %d: magic %q", len(out), off, body[off:off+2])
		}
		size := int(binary.BigEndian.Uint16(body[off+11 : off+13]))
		if off+13+size > len(body) {
			t.Fatalf("record %d at %d: size %d overruns the body", len(out), off, size)
		}
		out = append(out, pgsRecord{
			pts:  binary.BigEndian.Uint32(body[off+2 : off+6]),
			dts:  binary.BigEndian.Uint32(body[off+6 : off+10]),
			typ:  body[off+10],
			data: body[off+13 : off+13+size],
		})
		off += 13 + size
	}
	return out
}

// pgsBlock builds the Matroska side of a display set: type+size+payload per
// segment, no PG header.
func pgsBlock(segs ...pgsRecord) []byte {
	var out []byte
	for _, s := range segs {
		out = append(out, s.typ)
		out = binary.BigEndian.AppendUint16(out, uint16(len(s.data)))
		out = append(out, s.data...)
	}
	return out
}

func TestBuildPGSFile(t *testing.T) {
	segments := pgsBlock(
		pgsRecord{typ: 0x16, data: []byte{0x07, 0x80, 0x04}},
		pgsRecord{typ: 0x17, data: []byte{0x01, 0x00, 0x02}},
		pgsRecord{typ: 0x80},
	)
	out := BuildPGSFile([]Block{{StartMs: 2500, Data: segments}})
	got := parsePGS(t, out)
	if len(got) != 3 {
		t.Fatalf("%d records, want 3", len(got))
	}
	for i, r := range got {
		if r.pts != 2500*90 {
			t.Errorf("record %d PTS = %d, want %d", i, r.pts, 2500*90)
		}
		if r.dts != 0 {
			t.Errorf("record %d DTS = %d, want 0", i, r.dts)
		}
		if r.typ != []byte{0x16, 0x17, 0x80}[i] {
			t.Errorf("record %d type = %#x, want %#x", i, r.typ, []byte{0x16, 0x17, 0x80}[i])
		}
	}
	if !bytes.Equal(got[0].data, []byte{0x07, 0x80, 0x04}) {
		t.Errorf("record 0 payload = %x", got[0].data)
	}

	// Every segment of one block shares the block's PTS: two blocks at 2.5 s
	// and 5 s (a show and a clear) keep their own times.
	out = BuildPGSFile([]Block{
		{StartMs: 2500, Data: segments},
		{StartMs: 5000, Data: pgsBlock(pgsRecord{typ: 0x16, data: []byte{0x07}})},
	})
	got = parsePGS(t, out)
	if len(got) != 4 {
		t.Fatalf("%d records, want 4", len(got))
	}
	for i := 0; i < 3; i++ {
		if got[i].pts != 225000 {
			t.Errorf("first block record %d PTS = %d, want 225000", i, got[i].pts)
		}
	}
	if got[3].pts != 450000 {
		t.Errorf("second block PTS = %d, want 450000", got[3].pts)
	}
}

func TestBuildPGSFileDropsOverrunAndTrailingBytes(t *testing.T) {
	// A valid segment, then a segment whose size field claims more than the
	// block holds: the overrunning segment is dropped with the remainder.
	block := pgsBlock(pgsRecord{typ: 0x16, data: []byte{1, 2}})
	block = append(block, 0x14, 0x00, 0x10, 0xaa, 0xbb) // says 16, has 2
	out := BuildPGSFile([]Block{{StartMs: 1000, Data: block}})
	if got := parsePGS(t, out); len(got) != 1 || got[0].typ != 0x16 {
		t.Fatalf("records = %+v, want only the complete first segment", got)
	}

	// A one- or two-byte tail cannot hold a type and a size.
	for _, tail := range [][]byte{{0x16}, {0x16, 0x00}} {
		block := append(pgsBlock(pgsRecord{typ: 0x80}), tail...)
		if got := parsePGS(t, BuildPGSFile([]Block{{StartMs: 0, Data: block}})); len(got) != 1 {
			t.Errorf("tail %x: %d records, want 1", tail, len(got))
		}
	}
}

func TestBuildPGSFileTiming(t *testing.T) {
	for _, tc := range []struct {
		name string
		ms   int64
		want uint32
	}{
		{"zero", 0, 0},
		{"millisecond", 1, 90},
		{"one second", 1000, 90000},
		{"fractional", 2501, 225090},
		{"negative clamps to zero", -100, 0},
		{"overflow clamps to the u32 maximum", math.MaxInt64, math.MaxUint32},
	} {
		out := BuildPGSFile([]Block{{StartMs: tc.ms, Data: pgsBlock(pgsRecord{typ: 0x80})}})
		got := parsePGS(t, out)
		if len(got) != 1 || got[0].pts != tc.want {
			t.Errorf("%s: PTS = %v, want %d", tc.name, got, tc.want)
		}
	}
}

func TestBuildPGSFileEmpty(t *testing.T) {
	if out := BuildPGSFile(nil); len(out) != 0 {
		t.Errorf("nil blocks: %d bytes, want 0", len(out))
	}
	if out := BuildPGSFile([]Block{{StartMs: 1000}}); len(out) != 0 {
		t.Errorf("empty block: %d bytes, want 0", len(out))
	}
}

// FuzzBuildPGSFile: the rebuild must never panic on a malformed Matroska block,
// and every record it emits must be a well-formed PG record. The seed corpus
// covers a display set, an overrunning size, a short tail and an empty block.
func FuzzBuildPGSFile(f *testing.F) {
	f.Add(int64(2500), pgsBlock(
		pgsRecord{typ: 0x16, data: []byte{0x07, 0x80, 0x04}},
		pgsRecord{typ: 0x17, data: []byte{0x01}},
		pgsRecord{typ: 0x80},
	))
	f.Add(int64(0), []byte{0x14, 0x00, 0x10, 0xaa, 0xbb})
	f.Add(int64(-1), []byte{0x16, 0x00})
	f.Add(int64(math.MaxInt64), []byte{})
	f.Fuzz(func(t *testing.T, ms int64, data []byte) {
		out := BuildPGSFile([]Block{{StartMs: ms, Data: data}})
		wantPTS := uint32(0)
		if ms > 0 {
			if ms > math.MaxUint32/90 {
				wantPTS = math.MaxUint32
			} else {
				wantPTS = uint32(ms * 90)
			}
		}
		var consumed int
		for off := 0; off < len(out); {
			if len(out)-off < 13 {
				t.Fatalf("truncated header at %d", off)
			}
			if string(out[off:off+2]) != "PG" {
				t.Fatalf("bad magic at %d: %q", off, out[off:off+2])
			}
			if got := binary.BigEndian.Uint32(out[off+2 : off+6]); got != wantPTS {
				t.Fatalf("PTS = %d, want %d", got, wantPTS)
			}
			if dts := binary.BigEndian.Uint32(out[off+6 : off+10]); dts != 0 {
				t.Fatalf("DTS = %d, want 0", dts)
			}
			size := int(binary.BigEndian.Uint16(out[off+11 : off+13]))
			if off+13+size > len(out) {
				t.Fatalf("payload overruns at %d", off)
			}
			consumed += 3 + size
			off += 13 + size
		}
		// Only whole segments are emitted, so the consumed segment bytes can
		// never exceed the block.
		if consumed > len(data) {
			t.Fatalf("consumed %d bytes of a %d-byte block", consumed, len(data))
		}
	})
}
