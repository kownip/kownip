package mkv

import (
	"reflect"
	"testing"
)

// Regression test: frame offsets must advance past the lace header (count
// byte + size fields). parseLaces used to return only the sizes while
// parseBlock started the first frame at the header, so every laced frame
// pointed into header bytes instead of media data.
func TestParseLacesHeaderLen(t *testing.T) {
	pad := func(n int) []byte {
		b := make([]byte, n)
		for i := range b {
			b[i] = 0xAA
		}
		return b
	}
	cases := []struct {
		name       string
		payload    []byte
		flags      uint8
		wantSizes  []uint32
		wantHeader int
	}{
		// laceType = (flags & 0x06) >> 1.
		{"none", []byte{1, 2, 3, 4, 5}, 0x00, []uint32{5}, 0},
		// Fixed: count byte 2 -> 3 laces over 6 data bytes; header is the
		// count byte alone.
		{"fixed", append([]byte{2}, pad(6)...), 0x04, []uint32{2, 2, 2}, 1},
		// Xiph: count byte 1 -> 2 laces, first size 3 in one byte.
		{"xiph", append(append([]byte{1, 3}, pad(3)...), pad(4)...), 0x02, []uint32{3, 4}, 2},
		// Xiph with a 0xFF-continued size: first lace is 255+5.
		{"xiph-continued", append(append([]byte{1, 0xFF, 5}, pad(260)...), pad(7)...), 0x02, []uint32{260, 7}, 3},
		// EBML: count byte 1 -> 2 laces, first size 0x83 (1-byte vint, 3).
		{"ebml", append(append([]byte{1, 0x83}, pad(3)...), pad(4)...), 0x06, []uint32{3, 4}, 2},
	}
	for _, tc := range cases {
		sizes, header, err := parseLaces(tc.payload, tc.flags)
		if err != nil {
			t.Errorf("%s: unexpected error: %v", tc.name, err)
			continue
		}
		if !reflect.DeepEqual(sizes, tc.wantSizes) {
			t.Errorf("%s: sizes = %v, want %v", tc.name, sizes, tc.wantSizes)
		}
		if header != tc.wantHeader {
			t.Errorf("%s: header = %d, want %d", tc.name, header, tc.wantHeader)
		}
	}
}
