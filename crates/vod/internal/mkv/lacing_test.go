package mkv

import "testing"

// TestParseLacesHeaderLen pins the C's cur_pos advance: the frame data starts
// after the count byte and any size headers. Starting a frame on the lace
// header shifts every laced audio packet and breaks FLAC's sync code — the
// 26-minute fixture in the library exposes exactly that.
func TestParseLacesHeaderLen(t *testing.T) {
	const (
		noLacing = 0x00
		xiph     = 0x02
		fixed    = 0x04
		ebmlLace = 0x06
	)
	cases := []struct {
		name     string
		flags    uint8
		payload  []byte
		want     []uint32
		header   int
		wantData []byte
	}{
		{
			name:     "none",
			flags:    noLacing,
			payload:  []byte{0xAA, 0xBB, 0xCC},
			want:     []uint32{3},
			header:   0,
			wantData: []byte{0xAA, 0xBB, 0xCC},
		},
		{
			name:     "fixed",
			flags:    fixed,
			payload:  []byte{0x03, 0xA0, 0xA1, 0xB0, 0xB1, 0xC0, 0xC1, 0xD0, 0xD1},
			want:     []uint32{2, 2, 2, 2},
			header:   1,
			wantData: []byte{0xA0, 0xA1},
		},
		{
			name:     "xiph",
			flags:    xiph,
			payload:  []byte{0x01, 0x03, 0xA0, 0xA1, 0xA2, 0xB0},
			want:     []uint32{3, 1},
			header:   2,
			wantData: []byte{0xA0, 0xA1, 0xA2},
		},
		{
			name:  "xiph-continued",
			flags: xiph,
			// Count byte 1 -> 2 laces; first size is a 0xFF-continued
			// run (255+5 = 260), so the header is 3 bytes.
			payload:  append(append([]byte{0x01, 0xFF, 0x05}, bytesRepeat(0xA0, 260)...), bytesRepeat(0xB0, 7)...),
			want:     []uint32{260, 7},
			header:   3,
			wantData: bytesRepeat(0xA0, 260),
		},
		{
			name:     "ebml",
			flags:    ebmlLace,
			payload:  []byte{0x01, 0x83, 0xA0, 0xA1, 0xA2, 0xB0},
			want:     []uint32{3, 1},
			header:   2,
			wantData: []byte{0xA0, 0xA1, 0xA2},
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			sizes, header, err := parseLaces(tc.payload, tc.flags)
			if err != nil {
				t.Fatalf("parseLaces: %v", err)
			}
			if header != tc.header {
				t.Fatalf("header = %d, want %d", header, tc.header)
			}
			if len(sizes) != len(tc.want) {
				t.Fatalf("sizes = %v, want %v", sizes, tc.want)
			}
			for i := range sizes {
				if sizes[i] != tc.want[i] {
					t.Fatalf("sizes = %v, want %v", sizes, tc.want)
				}
			}
			got := tc.payload[header : header+int(sizes[0])]
			if string(got) != string(tc.wantData) {
				t.Fatalf("first frame = %x, want %x", got, tc.wantData)
			}
		})
	}
}

func bytesRepeat(b byte, n int) []byte {
	out := make([]byte, n)
	for i := range out {
		out[i] = b
	}
	return out
}
