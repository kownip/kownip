package mp4

import (
	"encoding/binary"
	"errors"
	"os"
	"testing"

	"github.com/kownip/vod/internal/media"
)

// Limit tests: every reference resource limit (vod/media_format.h:22-37)
// exercised end-to-end through ParseFile on patched fixtures, with a
// just-under-limit control per limit that must still parse.
//
// Patched bytes are rewritten in a COPY of the fixture; the corpus files are
// never touched. Patches target the FIRST trak's sample tables (video for
// avc_aac.mp4) unless noted.

func limitFixture(t *testing.T) []byte {
	t.Helper()
	data, err := os.ReadFile("../../tests/corpus/files/avc_aac.mp4")
	if err != nil {
		t.Fatalf("corpus: %v", err)
	}
	return append([]byte(nil), data...)
}

// boxPayload returns the absolute [start, end) payload range of the first
// top-level box named want in buf, requiring it to be fully present.
func boxPayload(t *testing.T, buf []byte, base int, want string) (int, int) {
	t.Helper()
	var found bool
	var s, e int
	_ = walkAtoms(buf, true, func(a atomInfo) error {
		if !found && a.name == want && !a.overflow {
			found = true
			s = base + a.start + a.hdrSize
			e = s + int(a.size)
		}
		return nil
	})
	if !found {
		t.Fatalf("box %q not found (fully present) at base %d", want, base)
	}
	return s, e
}

// descendBox walks path down nested boxes, returning the absolute payload
// range of the last one.
func descendBox(t *testing.T, buf []byte, path ...string) (int, int) {
	t.Helper()
	base, cur := 0, buf
	for _, name := range path {
		s, e := boxPayload(t, cur, base, name)
		base, cur = s, buf[s:e]
	}
	return base, base + len(cur)
}

// allBoxPayloads returns the absolute payload ranges of EVERY top-level box
// named want in buf.
func allBoxPayloads(buf []byte, want string) [][2]int {
	var out [][2]int
	_ = walkAtoms(buf, true, func(a atomInfo) error {
		if a.name == want && !a.overflow {
			s := a.start + a.hdrSize
			out = append(out, [2]int{s, s + int(a.size)})
		}
		return nil
	})
	return out
}

// TestFrameSizeLimit ports the MAX_FRAME_SIZE checks
// (vod/mp4/mp4_parser.c:1849 per-sample, vod/mp4/mp4_parser_base.c:319
// uniform): a 32-bit stsz sample of 10MB+1 is VOD_BAD_DATA (HTTP 404), while
// exactly 10MB is accepted.
func TestFrameSizeLimit(t *testing.T) {
	patchFirstSample := func(t *testing.T, size uint32) []byte {
		t.Helper()
		data := limitFixture(t)
		moovS, moovE := boxPayload(t, data, 0, "moov")
		traks := allBoxPayloads(data[moovS:moovE], "trak")
		if len(traks) == 0 {
			t.Fatal("no trak in moov")
		}
		tr := traks[0]
		base := moovS + tr[0]
		// Descend within the first trak only.
		s, e := boxPayload(t, data[base:moovS+tr[1]], base, "mdia")
		s, e = boxPayload(t, data[s:e], s, "minf")
		s, e = boxPayload(t, data[s:e], s, "stbl")
		s, e = boxPayload(t, data[s:e], s, "stsz")
		_ = e
		if binary.BigEndian.Uint32(data[s+4:s+8]) != 0 {
			t.Fatalf("fixture changed: first trak stsz is uniform-size, patch plan invalid")
		}
		binary.BigEndian.PutUint32(data[s+12:s+16], size)
		return data
	}

	over := patchFirstSample(t, media.MaxFrameSize+1)
	if _, err := ParseFile(over, ParseOptions{}); !errors.Is(err, ErrBadData) {
		t.Fatalf("10MB+1 sample: expected ErrBadData (VOD_BAD_DATA -> 404), got %v", err)
	}
	under := patchFirstSample(t, media.MaxFrameSize)
	if _, err := ParseFile(under, ParseOptions{}); err != nil {
		t.Fatalf("exactly-10MB sample must be accepted, got %v", err)
	}
}

// TestDurationLimit ports the MAX_DURATION_SEC checks
// (vod/mp4/mp4_parser.c:517 mdhd, :608 stts-total): a track duration one
// tick past 1M s is VOD_BAD_DATA (HTTP 404); exactly 1M s is accepted.
//
// Subtlety the test must respect: mdhd v0 stores duration in 32 bits, so at
// the fixtures' timescales (15360/48000) 1M s is UNREPRESENTABLE — the C's
// own check is vacuous there too (parse_be32, then a u64 compare). The
// boundary is therefore pinned twice: directly against parseMdhd with
// synthetic v0/v1 payloads at timescale 1000, and end-to-end by repatching a
// real trak to timescale 1000 with an over/under duration.
func TestDurationLimit(t *testing.T) {
	mkMdhd := func(v1 bool, timescale uint32, duration uint64) atomInfo {
		var p []byte
		if v1 {
			p = make([]byte, 36)
			p[0] = 1
			binary.BigEndian.PutUint32(p[20:24], timescale)
			binary.BigEndian.PutUint64(p[24:32], duration)
		} else {
			p = make([]byte, 24)
			binary.BigEndian.PutUint32(p[12:16], timescale)
			binary.BigEndian.PutUint32(p[16:20], uint32(duration))
		}
		return atomInfo{name: "mdhd", payload: p, size: uint64(len(p))}
	}
	for _, v1 := range []bool{false, true} {
		name := "v0"
		if v1 {
			name = "v1"
		}
		t.Run(name, func(t *testing.T) {
			const ts = 1000
			limit := uint64(media.MaxDurationSec) * ts
			if err := parseMdhd(&metaParse{}, mkMdhd(v1, ts, limit)); err != nil {
				t.Fatalf("exactly 1M s must be accepted, got %v", err)
			}
			if err := parseMdhd(&metaParse{}, mkMdhd(v1, ts, limit+1)); !errors.Is(err, ErrBadData) {
				t.Fatalf("1M s + 1 tick: expected ErrBadData (VOD_BAD_DATA -> 404), got %v", err)
			}
		})
	}

	t.Run("file", func(t *testing.T) {
		patchFirstMdhd := func(t *testing.T, over bool) []byte {
			t.Helper()
			data := limitFixture(t)
			moovS, moovE := boxPayload(t, data, 0, "moov")
			traks := allBoxPayloads(data[moovS:moovE], "trak")
			if len(traks) == 0 {
				t.Fatal("no trak in moov")
			}
			tr := traks[0]
			s, e := boxPayload(t, data[moovS+tr[0]:moovS+tr[1]], moovS+tr[0], "mdia")
			s, e = boxPayload(t, data[s:e], s, "mdhd")
			_ = e
			// Repatch to timescale 1000 (representable boundary) with an
			// over/under duration. The frame tables are timescale-agnostic
			// here: metadata rejection (or not) is decided before the walk.
			const ts = 1000
			limit := uint64(media.MaxDurationSec) * ts
			if over {
				limit++
			}
			if data[s] == 1 {
				binary.BigEndian.PutUint32(data[s+20:s+24], ts)
				binary.BigEndian.PutUint64(data[s+24:s+32], limit)
			} else {
				binary.BigEndian.PutUint32(data[s+12:s+16], ts)
				binary.BigEndian.PutUint32(data[s+16:s+20], uint32(limit))
			}
			return data
		}
		if _, err := ParseFile(patchFirstMdhd(t, true), ParseOptions{}); !errors.Is(err, ErrBadData) {
			t.Fatalf("duration 1M s + 1 tick: expected ErrBadData (VOD_BAD_DATA -> 404), got %v", err)
		}
		if _, err := ParseFile(patchFirstMdhd(t, false), ParseOptions{}); err != nil {
			t.Fatalf("duration exactly 1M s must be accepted, got %v", err)
		}
	})
}

// TestFrameCountLimit ports the max_frame_count guards
// (vod/mp4/mp4_parser.c:962,993,1079: VOD_BAD_DATA): a 64-frame budget on a
// 360-frame fixture is refused; the default budget parses. The control also
// proves no legitimate corpus file trips the reference default (1M).
func TestFrameCountLimit(t *testing.T) {
	data := limitFixture(t)
	if _, err := ParseFile(data, ParseOptions{MaxFrameCount: 64}); !errors.Is(err, ErrBadData) {
		t.Fatalf("64-frame budget: expected ErrBadData (VOD_BAD_DATA -> 404), got %v", err)
	}
	tracks, err := ParseFile(data, ParseOptions{})
	if err != nil {
		t.Fatalf("default budget must parse: %v", err)
	}
	var total uint32
	for _, tr := range tracks.Tracks {
		total += tr.FrameCount
	}
	t.Logf("fixture frames: %d (reference default budget %d)", total, media.DefaultMaxFrameCount)
	if total >= media.DefaultMaxFrameCount {
		t.Fatalf("corpus file needs %d frames: exceeds the reference default — finding, see report", total)
	}
}

// TestFramesSizeLimit covers the max_frames_size accumulator in parseStsz
// (total_frames_size > maxFramesSize -> ErrBadData): a 1KB budget on a 3MB
// fixture is refused; the default is unbounded in this port (1<<60, while
// the reference default is 16MB — reported, not asserted: no corpus file is
// near either).
func TestFramesSizeLimit(t *testing.T) {
	data := limitFixture(t)
	if _, err := ParseFile(data, ParseOptions{MaxFramesSize: 1024}); !errors.Is(err, ErrBadData) {
		t.Fatalf("1KB frames budget: expected ErrBadData, got %v", err)
	}
	if _, err := ParseFile(data, ParseOptions{}); err != nil {
		t.Fatalf("default budget must parse: %v", err)
	}
}

// dupTraks rebuilds the file with n copies of the first trak (identical
// bytes, identical track state): the count guard is order-independent, so
// clones exercise it exactly.
func dupTraks(t *testing.T, n int) []byte {
	t.Helper()
	data := limitFixture(t)
	var moovStart, moovHdr, moovEnd int
	_ = walkAtoms(data, false, func(a atomInfo) error {
		if a.name == "moov" {
			moovStart, moovHdr = a.start, a.hdrSize
			moovEnd = a.start + a.hdrSize + int(a.size)
		}
		return nil
	})
	if moovEnd == 0 {
		t.Fatal("no moov")
	}
	moov := data[moovStart:moovEnd]
	var head, firstTrak []byte
	var traks int
	_ = walkAtoms(moov[moovHdr:], true, func(a atomInfo) error {
		abs := moovHdr + a.start
		raw := moov[abs : abs+a.hdrSize+int(a.size)]
		if a.name == "trak" {
			traks++
			if firstTrak == nil {
				firstTrak = append([]byte(nil), raw...)
			}
			return nil
		}
		head = append(head, raw...)
		return nil
	})
	if traks == 0 {
		t.Fatal("no trak")
	}
	payload := append([]byte(nil), head...)
	for i := 0; i < n; i++ {
		payload = append(payload, firstTrak...)
	}
	out := append([]byte(nil), data[:moovStart]...)
	size := make([]byte, 8)
	binary.BigEndian.PutUint32(size, uint32(8+len(payload)))
	copy(size[4:], "moov")
	out = append(out, size...)
	out = append(out, payload...)
	return out
}

// TestTrackCountLimit pins MAX_TRACK_COUNT to the reference's exact boundary:
// `nelts > MAX_TRACK_COUNT` checked pre-push (vod/mp4/mp4_parser.c:2949), so 65
// tracks are ADMITTED and the 66th is refused with VOD_BAD_REQUEST (HTTP 400).
//
// History: the port originally used `len >= MaxTrackCount` and ErrBadData, i.e.
// it refused the 65th with 404. The hardening workstream found the divergence
// (T10-F1) and pinned it here rather than changing a file outside its ownership;
// the fix landed with this test.
func TestTrackCountLimit(t *testing.T) {
	if _, err := ParseFile(dupTraks(t, 64), ParseOptions{}); err != nil {
		t.Fatalf("64 tracks must be accepted, got %v", err)
	}
	if _, err := ParseFile(dupTraks(t, 65), ParseOptions{}); err != nil {
		t.Fatalf("65 tracks must be accepted (the C rejects only the 66th), got %v", err)
	}
	if _, err := ParseFile(dupTraks(t, 66), ParseOptions{}); !errors.Is(err, ErrBadRequest) {
		t.Fatalf("66 tracks: want ErrBadRequest (VOD_BAD_REQUEST -> HTTP 400), got %v", err)
	}
	if media.TrackCountExceeded(64) || !media.TrackCountExceeded(65) {
		t.Fatal("media.TrackCountExceeded must mirror the C `nelts > 64` rule (65 pushed -> reject next)")
	}
}
