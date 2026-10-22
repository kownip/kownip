// G10 regression: baseMediaDecodeTime of fMP4 segments must tile the decode
// timeline. tfdt(N) is the DECODE time of the fragment's first sample, so it
// equals the sum of the decode durations of every previous segment of that
// track; a value off by one frame repeats the previous segment's last DTS and
// leaves a hole at the next boundary (hevc_aac.mp4 used to emit
// 0, 357000, 717000 instead of 0, 360000, 720000 at 90 kHz).
//
// The invariant is checked over every corpus MP4/MKV served as fMP4 by both
// fMP4 protocols (HLS fMP4 and DASH) and every track selection those
// protocols accept, not just HEVC.
package httpx

import (
	"context"
	"encoding/binary"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/source"
)

// fragmentTraf is one traf of a fragment: the track it addresses, its tfdt,
// and the decode duration of the samples it carries.
type fragmentTraf struct {
	track   uint32
	tfdt    uint64
	dur     uint64
	samples int
}

// parseFragmentTrafs walks the moof of a fragment body and returns one entry
// per traf in wire order.
func parseFragmentTrafs(t *testing.T, body []byte) []fragmentTraf {
	t.Helper()
	var trafs []fragmentTraf
	walk := func(parent []byte, start int, visit func(typ string, payload []byte)) {
		for off := start; off+8 <= len(parent); {
			size := int(binary.BigEndian.Uint32(parent[off:]))
			if size == 1 && off+16 <= len(parent) {
				size = int(binary.BigEndian.Uint64(parent[off+8:]))
			}
			if size < 8 || off+size > len(parent) {
				return
			}
			visit(string(parent[off+4:off+8]), parent[off+8:off+size])
			off += size
		}
	}
	walk(body, 0, func(typ string, moof []byte) {
		if typ != "moof" {
			return
		}
		walk(moof, 0, func(typ string, traf []byte) {
			if typ != "traf" {
				return
			}
			var out fragmentTraf
			walk(traf, 0, func(typ string, box []byte) {
				switch typ {
				case "tfhd":
					if len(box) >= 8 {
						out.track = binary.BigEndian.Uint32(box[4:])
					}
				case "tfdt":
					if len(box) < 8 {
						return
					}
					if box[0] == 1 {
						if len(box) >= 12 {
							out.tfdt = binary.BigEndian.Uint64(box[4:])
						}
					} else {
						out.tfdt = uint64(binary.BigEndian.Uint32(box[4:]))
					}
				case "trun":
					if len(box) < 8 {
						return
					}
					flags := binary.BigEndian.Uint32(box[0:])
					count := int(binary.BigEndian.Uint32(box[4:]))
					pos := 8
					if flags&0x000001 != 0 {
						pos += 4
					}
					if flags&0x000004 != 0 {
						pos += 4
					}
					entry := 0
					if flags&0x000100 != 0 {
						entry += 4
					}
					if flags&0x000200 != 0 {
						entry += 4
					}
					if flags&0x000400 != 0 {
						entry += 4
					}
					if flags&0x000800 != 0 {
						entry += 4
					}
					if entry == 0 || pos+count*entry > len(box) {
						out.samples = count
						return
					}
					for i := 0; i < count; i++ {
						e := box[pos+i*entry:]
						out.dur += uint64(binary.BigEndian.Uint32(e))
					}
					out.samples = count
				}
			})
			trafs = append(trafs, out)
		})
	})
	return trafs
}

func g10Corpus(t *testing.T) (*Engine, []string) {
	t.Helper()
	corpus, err := filepath.Abs("../../tests/corpus/files")
	if err != nil {
		t.Fatal(err)
	}
	entries, err := os.ReadDir(corpus)
	if err != nil {
		t.Skipf("corpus not available: %v", err)
	}
	e, err := NewEngine(source.DirSource{Root: corpus}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	var names []string
	for _, ent := range entries {
		name := ent.Name()
		if ent.IsDir() {
			continue
		}
		if strings.HasSuffix(name, ".mp4") || strings.HasSuffix(name, ".mkv") {
			names = append(names, name)
		}
	}
	if len(names) == 0 {
		t.Skip("no MP4/MKV fixtures in the corpus")
	}
	return e, names
}

// checkFragmentTimeline builds every segment of one (protocol, selection) and
// returns the tfdt chain per traf. tmpl is the fixture-substituted URI
// template with a single %d for the segment number. Segments stop at the
// first 404.
func checkFragmentTimeline(t *testing.T, e *Engine, asset *Asset, name, tmpl string) [][]uint64 {
	t.Helper()
	// Keyed by tfhd track_ID, not by traf position: since a fragment omits a
	// traf for a track with no samples (J2), a tail segment carries one traf
	// for track 2 where earlier segments carried tracks 1 and 2. Keying by
	// position would compare the audio tfdt against the video accumulator.
	acc := map[uint32]uint64{}
	var chain [][]uint64
	for seg := 1; seg <= 64; seg++ {
		route, err := ParseRoute(fmt.Sprintf(tmpl, seg))
		if err != nil {
			t.Fatalf("%s %s: %v", name, tmpl, err)
		}
		body, _, err := e.FragmentBody(route, asset)
		if err != nil {
			if StatusCode(err) == 404 {
				break
			}
			t.Fatalf("%s %s seg %d: %v", name, tmpl, seg, err)
		}
		trafs := parseFragmentTrafs(t, body)
		if len(trafs) == 0 {
			t.Fatalf("%s %s seg %d: fragment has no traf", name, tmpl, seg)
		}
		row := make([]uint64, len(trafs))
		for i, tr := range trafs {
			row[i] = tr.tfdt
			if tr.samples == 0 {
				continue
			}
			if tr.tfdt != acc[tr.track] {
				t.Errorf("%s %s seg %d traf %d (track %d): tfdt %d, want the previous segments' decode total %d (off by %d)",
					name, tmpl, seg, i, tr.track, tr.tfdt, acc[tr.track], int64(tr.tfdt)-int64(acc[tr.track]))
			}
			acc[tr.track] += tr.dur
		}
		chain = append(chain, row)
	}
	if len(chain) == 0 {
		t.Fatalf("%s %s: no segment served", name, tmpl)
	}
	if chain[0][0] != 0 {
		t.Errorf("%s %s: first tfdt %d, want 0", name, tmpl, chain[0][0])
	}
	return chain
}

func TestFragmentTfdtTimeline(t *testing.T) {
	e, names := g10Corpus(t)
	patterns := []string{
		"/hlsfmp4/%s/seg-%%d-v1-a1.m4s",
		"/hlsfmp4/%s/seg-%%d-v1.m4s",
		"/hlsfmp4/%s/seg-%%d-a1.m4s",
		"/dash/%s/fragment-%%d-v1.m4s",
		"/dash/%s/fragment-%%d-a1.m4s",
	}
	compared := 0
	for _, name := range names {
		asset, err := e.LoadAsset(context.Background(), name)
		if err != nil {
			t.Logf("%s: not loadable (%v); the corpus-level tests cover it", name, err)
			continue
		}
		served := 0
		for _, pattern := range patterns {
			tmpl := fmt.Sprintf(pattern, name)
			route, err := ParseRoute(fmt.Sprintf(tmpl, 1))
			if err != nil {
				t.Fatalf("%s: %v", name, err)
			}
			if _, err := e.ServeTracks(route, asset); err != nil {
				// This selection has no such track in this file.
				continue
			}
			checkFragmentTimeline(t, e, asset, name, tmpl)
			served++
			compared++
		}
		if served == 0 {
			// VP9/Opus serves WebM, not fMP4, so it has no tfdt to check.
			t.Logf("%s: no fMP4 selection is servable (not an fMP4 container)", name)
		}
	}
	if compared == 0 {
		t.Fatal("no fMP4 output was compared")
	}
	t.Logf("checked %d file/selection timelines over %d fixtures", compared, len(names))
}

// TestFragmentTfdtPinned pins the measured chains from the G10 report: the
// HEVC video track (B-frames, initial composition delay 6000, 30 fps) steps
// by exactly one segment duration. DASH uses the nominal 4000 ms grid; HLS
// fMP4 uses the asset's key-frame grid (hevc_aac.mp4's stss marks every 30th
// sample, so its first window is 4966 ms and the next two start at 447000 and
// 807000).
func TestFragmentTfdtPinned(t *testing.T) {
	e, _ := g10Corpus(t)
	cases := []struct {
		fixture string
		pattern string
		want    []uint64
	}{
		{"hevc_aac.mp4", "/dash/%s/fragment-%%d-v1.m4s", []uint64{0, 360000, 720000}},
		{"hevc_aac.mp4", "/hlsfmp4/%s/seg-%%d-v1.m4s", []uint64{0, 447000, 807000}},
		{"hevc_aac.mp4", "/hlsfmp4/%s/seg-%%d-v1-a1.m4s", []uint64{0, 447000, 807000}},
		{"avc_aac.mp4", "/dash/%s/fragment-%%d-v1.m4s", []uint64{0, 360000, 720000}},
		{"avc_aac.mp4", "/hlsfmp4/%s/seg-%%d-v1.m4s", []uint64{0, 360000, 720000}},
	}
	for _, c := range cases {
		asset, err := e.LoadAsset(context.Background(), c.fixture)
		if err != nil {
			t.Fatal(err)
		}
		tmpl := fmt.Sprintf(c.pattern, c.fixture)
		chain := checkFragmentTimeline(t, e, asset, c.fixture, tmpl)
		if len(chain) < len(c.want) {
			t.Fatalf("%s %s: %d segments, want at least %d", c.fixture, c.pattern, len(chain), len(c.want))
		}
		for seg := range c.want {
			if got := chain[seg][0]; got != c.want[seg] {
				t.Errorf("%s %s seg %d: tfdt %d, want %d", c.fixture, c.pattern, seg+1, got, c.want[seg])
			}
		}
	}
}
