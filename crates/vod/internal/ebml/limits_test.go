package ebml

import (
	"errors"
	"testing"
)

// TestElementSizeCaps pins the per-type size caps from ebml_max_sizes[]
// (vod/mkv/ebml.c:31-38), enforced in ebml_parse_element
// (vod/mkv/ebml.c:222-234): UINT/FLOAT 8, STRING 16MB, BINARY 256MB, MASTER
// uncapped. Every violation is VOD_BAD_DATA (HTTP 404).
//
// The over-cap cases use a cursor whose End runs past the backing buffer so
// the size passes the scope check and reaches the cap check without a 16MB
// allocation; the controls use small real buffers and parse for real.
func TestElementSizeCaps(t *testing.T) {
	// 8-byte VInt size encoding of v (marker-stripped value == v).
	size8 := func(v uint64) []byte {
		return []byte{0x01, byte(v >> 48), byte(v >> 40), byte(v >> 32),
			byte(v >> 24), byte(v >> 16), byte(v >> 8), byte(v)}
	}

	t.Run("string-over", func(t *testing.T) {
		c := &Cursor{Buf: size8(MaxStringSize + 1), Pos: 0, End: 1 << 30}
		if err := c.ParseElement(&Spec{ID: 0x86, Type: TypeString}); !errors.Is(err, ErrBadData) {
			t.Fatalf("16MB+1 string: expected ErrBadData, got %v", err)
		}
	})
	t.Run("string-at", func(t *testing.T) {
		body := make([]byte, 100)
		buf := append([]byte{0xE4}, body...) // 1-byte size 100
		var got []byte
		c := &Cursor{Buf: buf, Pos: 0, End: len(buf)}
		if err := c.ParseElement(&Spec{ID: 0x86, Type: TypeString, Set: func(v Value) { got = v.Str }}); err != nil {
			t.Fatalf("100B string must parse, got %v", err)
		}
		if len(got) != 100 {
			t.Fatalf("got %d bytes, want 100", len(got))
		}
	})
	t.Run("binary-over", func(t *testing.T) {
		c := &Cursor{Buf: size8(MaxBinarySize + 1), Pos: 0, End: 1 << 31}
		if err := c.ParseElement(&Spec{ID: 0x63A2, Type: TypeBinary}); !errors.Is(err, ErrBadData) {
			t.Fatalf("256MB+1 binary: expected ErrBadData, got %v", err)
		}
	})
	t.Run("uint-over", func(t *testing.T) {
		c := &Cursor{Buf: []byte{0x89}, Pos: 0, End: 100} // 1-byte size 9
		if err := c.ParseElement(&Spec{ID: 0xD7, Type: TypeUint}); !errors.Is(err, ErrBadData) {
			t.Fatalf("9-byte uint: expected ErrBadData, got %v", err)
		}
	})
	t.Run("uint-at", func(t *testing.T) {
		buf := []byte{0x88, 1, 2, 3, 4, 5, 6, 7, 8} // 1-byte size 8
		var got uint64
		c := &Cursor{Buf: buf, Pos: 0, End: len(buf)}
		if err := c.ParseElement(&Spec{ID: 0xD7, Type: TypeUint, Set: func(v Value) { got = v.Uint }}); err != nil {
			t.Fatalf("8-byte uint must parse, got %v", err)
		}
		if got != 0x0102030405060708 {
			t.Fatalf("got %x", got)
		}
	})
	t.Run("float-over", func(t *testing.T) {
		c := &Cursor{Buf: []byte{0x89}, Pos: 0, End: 100} // 1-byte size 9
		if err := c.ParseElement(&Spec{ID: 0x4489, Type: TypeFloat}); !errors.Is(err, ErrBadData) {
			t.Fatalf("9-byte float: expected ErrBadData, got %v", err)
		}
	})
}
