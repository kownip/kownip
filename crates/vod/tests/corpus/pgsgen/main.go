// Package main writes the PGS (.sup) subtitle fixture for the media corpus.
//
// ffmpeg decodes PGS but cannot encode it, so the fixture is written here. It
// is a fixed set of three captions: a white box with a black border at
// (760, 900) on a 1920x1080 canvas, shown at 2.5-5.0 s, 9.0-11.0 s and
// 13.0-14.5 s. Each caption is an epoch-start display set followed by a clear
// display set, which is how a PGS stream ends a caption on screen. The output
// is deterministic (no timestamps or random data), so its checksum is stable.
package main

import (
	"encoding/binary"
	"fmt"
	"math"
	"os"
)

const (
	clock90k = 90000

	canvasW, canvasH = 1920, 1080
	boxX, boxY       = 760, 900
	boxW, boxH       = 400, 80
	borderPx         = 4

	// Palette indices. Entry 0 is fully transparent so the video shows
	// through everywhere outside the box.
	colTransparent = 0
	colWhite       = 1
	colBlack       = 2

	segPCS = 0x16
	segWDS = 0x17
	segPDS = 0x14
	segODS = 0x15
	segEND = 0x80
)

// caption is one shown interval in seconds.
type caption struct{ start, end float64 }

var captions = []caption{{2.5, 5.0}, {9.0, 11.0}, {13.0, 14.5}}

func main() {
	if err := run(os.Args[1:]); err != nil {
		fmt.Fprintln(os.Stderr, "pgsgen:", err)
		os.Exit(1)
	}
}

func run(args []string) error {
	if len(args) != 1 {
		return fmt.Errorf("usage: pgsgen <out.sup>")
	}
	if err := os.WriteFile(args[0], build(), 0o644); err != nil {
		return fmt.Errorf("write %s: %w", args[0], err)
	}
	return nil
}

// build returns the whole .sup stream: for every caption, the show display
// set and then the clear display set.
func build() []byte {
	rle := encodeRLE(boxPixels(), boxW, boxH)
	var out []byte
	num := uint16(0)
	for _, c := range captions {
		out = appendShow(out, toPTS(c.start), num, rle)
		num++
		out = appendClear(out, toPTS(c.end), num)
		num++
	}
	return out
}

func toPTS(sec float64) uint32 {
	return uint32(math.Round(sec * clock90k))
}

// boxPixels returns the palette indices of the box, row-major. The border is
// black and the interior white; every pixel is opaque.
func boxPixels() []byte {
	pix := make([]byte, boxW*boxH)
	for y := range boxH {
		for x := range boxW {
			c := byte(colWhite)
			if x < borderPx || x >= boxW-borderPx || y < borderPx || y >= boxH-borderPx {
				c = colBlack
			}
			pix[y*boxW+x] = c
		}
	}
	return pix
}

// appendShow writes an epoch-start display set that shows the box.
func appendShow(out []byte, pts uint32, num uint16, rle []byte) []byte {
	out = appendSegment(out, pts, segPCS, pcs(num, pcsEpochStart, true))
	out = appendSegment(out, pts, segWDS, wds())
	out = appendSegment(out, pts, segPDS, pds())
	out = appendSegment(out, pts, segODS, ods(rle))
	return appendSegment(out, pts, segEND, nil)
}

// appendClear writes a display set with no objects, which removes the box.
func appendClear(out []byte, pts uint32, num uint16) []byte {
	out = appendSegment(out, pts, segPCS, pcs(num, pcsNormal, false))
	out = appendSegment(out, pts, segWDS, wds())
	return appendSegment(out, pts, segEND, nil)
}

// appendSegment writes one PGS segment header ("PG", PTS, DTS, type, size)
// followed by its payload. DTS is zero: decoders ignore it for PGS.
func appendSegment(out []byte, pts uint32, typ byte, payload []byte) []byte {
	out = append(out, 'P', 'G')
	out = binary.BigEndian.AppendUint32(out, pts)
	out = binary.BigEndian.AppendUint32(out, 0)
	out = append(out, typ)
	out = binary.BigEndian.AppendUint16(out, uint16(len(payload)))
	return append(out, payload...)
}

const (
	pcsNormal     = 0x00
	pcsEpochStart = 0x80
)

// pcs is the presentation composition segment. A display set with an object
// carries one composition object at the box position, shown from palette 0.
func pcs(num uint16, state byte, withObject bool) []byte {
	b := binary.BigEndian.AppendUint16(nil, canvasW)
	b = binary.BigEndian.AppendUint16(b, canvasH)
	b = append(b, 0x10) // frame rate code (23.976); decoders ignore it
	b = binary.BigEndian.AppendUint16(b, num)
	b = append(b, state, 0x00, 0x00) // palette update flag, palette id
	if !withObject {
		return append(b, 0x00)
	}
	b = append(b, 0x01)
	b = binary.BigEndian.AppendUint16(b, 0) // object id
	b = append(b, 0x00)                     // window id
	b = append(b, 0x00)                     // not cropped, not forced
	b = binary.BigEndian.AppendUint16(b, boxX)
	return binary.BigEndian.AppendUint16(b, boxY)
}

// wds is the window definition segment: one window that covers the box.
func wds() []byte {
	b := []byte{0x01, 0x00}
	b = binary.BigEndian.AppendUint16(b, boxX)
	b = binary.BigEndian.AppendUint16(b, boxY)
	b = binary.BigEndian.AppendUint16(b, boxW)
	return binary.BigEndian.AppendUint16(b, boxH)
}

// pds is the palette definition segment. Luma uses limited range (white 235,
// black 16); chroma is neutral (128). Alpha 0 makes entry 0 transparent.
func pds() []byte {
	return []byte{
		0x00, 0x00, // palette id, palette version
		colTransparent, 16, 128, 128, 0,
		colWhite, 235, 128, 128, 255,
		colBlack, 16, 128, 128, 255,
	}
}

// ods is the object definition segment: the whole box as one first-and-last
// fragment. The data length counts the width and height fields too.
func ods(rle []byte) []byte {
	n := len(rle) + 4
	b := []byte{0x00, 0x00, 0x00, 0xC0, byte(n >> 16), byte(n >> 8), byte(n)}
	b = binary.BigEndian.AppendUint16(b, boxW)
	b = binary.BigEndian.AppendUint16(b, boxH)
	return append(b, rle...)
}

// encodeRLE run-length encodes the palette indices row by row, using the PGS
// object encoding: single non-zero pixels, colour runs, and zero (transparent)
// runs, each closed by an end-of-line marker.
func encodeRLE(pix []byte, w, h int) []byte {
	var out []byte
	for y := range h {
		row := pix[y*w : (y+1)*w]
		for x := 0; x < len(row); {
			c := row[x]
			n := 1
			for x+n < len(row) && row[x+n] == c && n < 16383 {
				n++
			}
			out = appendRun(out, c, n)
			x += n
		}
		out = append(out, 0x00, 0x00)
	}
	return out
}

// appendRun writes n pixels of colour c. Lengths are 1 to 16383.
func appendRun(out []byte, c byte, n int) []byte {
	if c == colTransparent {
		if n <= 63 {
			return append(out, 0x00, byte(n))
		}
		return append(out, 0x00, 0x40|byte(n>>8), byte(n))
	}
	switch {
	case n == 1:
		return append(out, c)
	case n == 2:
		return append(out, c, c)
	case n <= 63:
		return append(out, 0x00, 0x80|byte(n), c)
	default:
		return append(out, 0x00, 0xC0|byte(n>>8), byte(n), c)
	}
}
