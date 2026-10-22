package ebml

import (
	"errors"
	"math"
	"testing"
)

// VInt vectors: first byte's MSB position sets the length (ebml.c:55-97).
func TestReadNumLengths(t *testing.T) {
	cases := []struct {
		name      string
		buf       []byte
		maxSize   int
		stripBit  bool
		want      uint64
		wantBytes int
	}{
		// IDs keep the marker bit (remove_first_bit=0).
		{"id-1byte", []byte{0xA3}, 4, false, 0xA3, 1},
		{"id-4byte", []byte{0x1A, 0x45, 0xDF, 0xA3}, 4, false, 0x1A45DFA3, 4},
		// Sizes strip it (remove_first_bit=1).
		{"size-1byte", []byte{0xA3}, 8, true, 0x23, 1},
		{"size-value-1", []byte{0x81}, 8, true, 0x01, 1},
		{"size-2byte", []byte{0x40, 0x2A}, 8, true, 0x2A, 2},
		{"size-8byte", []byte{0x01, 0x00, 0x00, 0x00, 0x00, 0x30, 0xDB, 0xB1}, 8, true, 0x30DBB1, 8},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			c := &Cursor{Buf: tc.buf, Pos: 0, End: len(tc.buf)}
			got, n, err := c.ReadNum(tc.maxSize, tc.stripBit)
			if err != nil {
				t.Fatalf("ReadNum: %v", err)
			}
			if got != tc.want || n != tc.wantBytes {
				t.Fatalf("got (%x, %d), want (%x, %d)", got, n, tc.want, tc.wantBytes)
			}
		})
	}
}

func TestReadNumLimits(t *testing.T) {
	// A 4-byte ID read with max_size 4 is fine; with 3 it fails (ebml.c:74-79).
	c := &Cursor{Buf: []byte{0x1A, 0x45, 0xDF, 0xA3}, Pos: 0, End: 4}
	if _, _, err := c.ReadNum(3, false); !errors.Is(err, ErrBadData) {
		t.Fatalf("expected ErrBadData, got %v", err)
	}
	// Truncated input fails.
	c = &Cursor{Buf: []byte{0x1A, 0x45}, Pos: 0, End: 2}
	if _, _, err := c.ReadNum(4, false); !errors.Is(err, ErrBadData) {
		t.Fatalf("expected ErrBadData, got %v", err)
	}
}

func TestUnknownSize(t *testing.T) {
	// IsUnknownSize takes the marker-stripped value: 1-byte 0xFF strips to
	// 0x7F, 8-byte 0x01+0xFF*7 strips to 2^56-1 (ebml.h:8).
	if !IsUnknownSize(0x7F, 1) {
		t.Fatal("stripped 0x7F/1 should be unknown")
	}
	if !IsUnknownSize(0xFFFFFFFFFFFFFF, 8) {
		t.Fatal("8-byte all-ones should be unknown")
	}
	if IsUnknownSize(0x30DBB1, 8) {
		t.Fatal("0x30DBB1/8 should be known")
	}
	// Unknown size consumes the rest of the scope (ebml.c:115-118).
	c := &Cursor{Buf: []byte{0xFF, 1, 2, 3}, Pos: 0, End: 4}
	size, err := c.ReadSize(false)
	if err != nil || size != 3 {
		t.Fatalf("got (%d, %v), want (3, nil)", size, err)
	}
	// Known size larger than the scope fails without truncate (ebml.c:131-134).
	c = &Cursor{Buf: []byte{0x8A, 1, 2}, Pos: 0, End: 3}
	if _, err := c.ReadSize(false); !errors.Is(err, ErrBadData) {
		t.Fatalf("expected ErrBadData, got %v", err)
	}
	// ... and clamps with truncate (EBML_TRUNCATE_SIZE, ebml.c:125-129).
	c = &Cursor{Buf: []byte{0x8A, 1, 2}, Pos: 0, End: 3}
	size, err = c.ReadSize(true)
	if err != nil || size != 2 {
		t.Fatalf("got (%d, %v), want (2, nil)", size, err)
	}
}

func TestFloat(t *testing.T) {
	// Duration 12000.0 as big-endian float64 (ebml.c:154: Matroska is big-endian).
	c := &Cursor{Buf: []byte{0x40, 0xC7, 0x70, 0x00, 0x00, 0x00, 0x00, 0x00}, Pos: 0, End: 8}
	v, err := c.readFloat(8)
	if err != nil || v != 12000.0 {
		t.Fatalf("got (%v, %v), want (12000, nil)", v, err)
	}
	// float32 round-trips through the same byte-swap.
	bits := math.Float32bits(1.5)
	buf := []byte{byte(bits >> 24), byte(bits >> 16), byte(bits >> 8), byte(bits)}
	c = &Cursor{Buf: buf, Pos: 0, End: 4}
	v, err = c.readFloat(4)
	if err != nil || v != 1.5 {
		t.Fatalf("got (%v, %v), want (1.5, nil)", v, err)
	}
	// Size 0 yields 0; anything else is bad data (ebml.c:162,189-193).
	c = &Cursor{Buf: nil, Pos: 0, End: 0}
	if v, err = c.readFloat(0); err != nil || v != 0 {
		t.Fatalf("got (%v, %v), want (0, nil)", v, err)
	}
	if _, err = c.readFloat(2); !errors.Is(err, ErrBadData) {
		t.Fatalf("expected ErrBadData, got %v", err)
	}
}

func TestMasterWalkSkipsUnknown(t *testing.T) {
	// Info with TimecodeScale=1000000, an unknown Void element, and Duration.
	// Unknown IDs are skipped safely by size (ebml.c:304-335 + ParseSingle).
	buf := []byte{
		0x2A, 0xD7, 0xB1, 0x83, 0x0F, 0x42, 0x40, // TimecodeScale=1000000
		0xEC, 0x84, 0x00, 0x00, 0x00, 0x00, // Void (unknown to this table), size 4
		0x44, 0x89, 0x88, 0x40, 0xC7, 0x70, 0x00, 0x00, 0x00, 0x00, 0x00, // Duration=12000.0
	}
	var timescale uint64
	var duration float64
	specs := []*Spec{
		{ID: 0x2AD7B1, Type: TypeUint, Set: func(v Value) { timescale = v.Uint }},
		{ID: 0x4489, Type: TypeFloat, Set: func(v Value) { duration = v.Float }},
	}
	c := &Cursor{Buf: buf, Pos: 0, End: len(buf)}
	if err := c.ParseMaster(specs); err != nil {
		t.Fatalf("ParseMaster: %v", err)
	}
	if timescale != 1000000 || duration != 12000.0 {
		t.Fatalf("got (%d, %v), want (1000000, 12000)", timescale, duration)
	}
}

func TestParseHeader(t *testing.T) {
	// Minimal EBML header with doctype "matroska", from the corpus files' shape.
	buf := []byte{
		0x1A, 0x45, 0xDF, 0xA3, 0xA3, // EBML header, size 0x23=35
		0x42, 0x86, 0x81, 0x01, // EBMLVersion=1
		0x42, 0xF7, 0x81, 0x01, // EBMLReadVersion=1
		0x42, 0xF2, 0x81, 0x04, // EBMLMaxIDLength=4
		0x42, 0xF3, 0x81, 0x08, // EBMLMaxSizeLength=8
		0x42, 0x82, 0x88, 'm', 'a', 't', 'r', 'o', 's', 'k', 'a', // DocType
		0x42, 0x87, 0x81, 0x02, // DocTypeVersion=2
		0x42, 0x85, 0x81, 0x02, // DocTypeReadVersion=2
	}
	c := &Cursor{Buf: buf, Pos: 0, End: len(buf)}
	h, err := c.ParseHeader()
	if err != nil {
		t.Fatalf("ParseHeader: %v", err)
	}
	if string(h.DocType) != "matroska" {
		t.Fatalf("doctype %q", h.DocType)
	}
	// Version > 1 is rejected (ebml.c:371-380).
	buf[9] = 0x02
	c = &Cursor{Buf: buf, Pos: 0, End: len(buf)}
	if _, err := c.ParseHeader(); !errors.Is(err, ErrBadData) {
		t.Fatalf("expected ErrBadData, got %v", err)
	}
}

// ReadElementHeader reads id and size without the payload: a 4-byte id with a
// 1-byte size, an 8-byte unknown size, and a header cut short.
func TestReadElementHeader(t *testing.T) {
	h, err := ReadElementHeader([]byte{0x1F, 0x43, 0xB6, 0x75, 0x84, 0x00, 0x00, 0x01, 0x02})
	if err != nil {
		t.Fatalf("Cluster header: %v", err)
	}
	if h.ID != 0x1F43B675 || h.Size != 4 || h.Unknown || h.Len != 5 {
		t.Errorf("Cluster header = %+v, want id 0x1F43B675 size 4 len 5", h)
	}

	h, err = ReadElementHeader([]byte{0x18, 0x53, 0x80, 0x67, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF})
	if err != nil {
		t.Fatalf("unknown-size Segment header: %v", err)
	}
	if !h.Unknown || h.Len != 12 {
		t.Errorf("Segment header = %+v, want unknown size, len 12", h)
	}

	if _, err := ReadElementHeader([]byte{0x1F, 0x43, 0xB6}); !errors.Is(err, ErrBadData) {
		t.Errorf("truncated header error = %v, want ErrBadData", err)
	}
}
