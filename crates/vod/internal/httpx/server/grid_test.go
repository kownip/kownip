// Grid regression: the /hls/ location serves fMP4 for non-AVC video (HEVC
// today), and its media playlist is built on the key-frame-aligned grid
// (handleHLSIndex asks the resolved container). The segment bodies used to
// pick their grid from the PROTOCOL instead (FragmentBody: route.Proto ==
// ProtoHLSFMP4), so /hls/hevc_aac.mp4 declared EXTINF 4.966/4.000/3.034 on
// 4.000 s nominal windows: the playlist and the bytes disagreed and the
// segments differed from /hlsfmp4/ (md5 differ).
//
// The test drives the real handler for both locations and checks
// (1) every declared EXTINF matches the sample duration of the segment it
// names, and (2) /hls/ and /hlsfmp4/ serve byte-identical segments for the
// same fixture.
package server

import (
	"context"
	"encoding/binary"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"os"
	"strconv"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/hls"
	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/source"
)

type segmentTraf struct {
	track   uint32
	dur     uint64
	samples int
}

// gridTolerance bounds how far a segment's actual sample duration may be from
// the EXTINF that names it. EXTINF is the nominal grid; the samples a window
// actually contains overrun a boundary by up to one audio frame (measured:
// 11 ms on hevc_aac.mp4, 32 ms on avc_flac.mkv), which no player treats as a
// mismatch. The grid bug this guards against was ~1 s per segment.
const gridTolerance = 0.050

// parseSegmentTrafs returns one entry per traf of a fragment, with the trun
// sample durations summed. Flags handling mirrors internal/httpx/tfdt_test.go.
func parseSegmentTrafs(t *testing.T, body []byte) []segmentTraf {
	t.Helper()
	var trafs []segmentTraf
	walk := func(buf []byte, fn func(typ string, payload []byte)) {
		for off := 0; off+8 <= len(buf); {
			size := int(binary.BigEndian.Uint32(buf[off:]))
			if size < 8 || off+size > len(buf) {
				return
			}
			fn(string(buf[off+4:off+8]), buf[off+8:off+size])
			off += size
		}
	}
	walk(body, func(typ string, moof []byte) {
		if typ != "moof" {
			return
		}
		walk(moof, func(typ string, traf []byte) {
			if typ != "traf" {
				return
			}
			var out segmentTraf
			walk(traf, func(typ string, box []byte) {
				switch typ {
				case "tfhd":
					if len(box) >= 8 {
						out.track = binary.BigEndian.Uint32(box[4:])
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
					for _, bit := range []uint32{0x000100, 0x000200, 0x000400, 0x000800} {
						if flags&bit != 0 {
							entry += 4
						}
					}
					if entry == 0 || pos+count*entry > len(box) {
						return
					}
					for i := 0; i < count; i++ {
						out.dur += uint64(binary.BigEndian.Uint32(box[pos+i*entry:]))
					}
					out.samples = count
				}
			})
			trafs = append(trafs, out)
		})
	})
	return trafs
}

type indexEntry struct {
	extinf float64
	uri    string
}

func parseIndex(t *testing.T, body []byte) []indexEntry {
	t.Helper()
	var out []indexEntry
	lines := strings.Split(string(body), "\n")
	for i := 0; i < len(lines); i++ {
		line := strings.TrimSpace(lines[i])
		if !strings.HasPrefix(line, "#EXTINF:") {
			continue
		}
		v, err := strconv.ParseFloat(strings.TrimSuffix(strings.TrimPrefix(line, "#EXTINF:"), ","), 64)
		if err != nil {
			t.Fatalf("EXTINF %q: %v", line, err)
		}
		for j := i + 1; j < len(lines); j++ {
			if u := strings.TrimSpace(lines[j]); u != "" && !strings.HasPrefix(u, "#") {
				out = append(out, indexEntry{extinf: v, uri: u})
				break
			}
		}
	}
	return out
}

// TestHLSAutoFMP4GridMatchesSegments pins the HEVC /hls/ case: the playlist
// durations must describe the bytes, and the bytes must be the ones /hlsfmp4/
// serves (both are fMP4 with the same aligned grid).
func TestHLSAutoFMP4GridMatchesSegments(t *testing.T) {
	root := corpusDir(t)
	requireCorpusFile(t, root, "hevc_aac.mp4")
	h := testServer(t, root)

	hlsPath := "/hls/hevc_aac.mp4/index-v1-a1.m3u8"
	status, body := fetch(t, h, hlsPath)
	if status != http.StatusOK {
		t.Fatalf("%s: status %d", hlsPath, status)
	}
	entries := parseIndex(t, body)
	if len(entries) < 4 {
		t.Fatalf("%s: %d entries, want at least 4", hlsPath, len(entries))
	}
	for i, e := range entries {
		segPath := strings.TrimSuffix(hlsPath, "index-v1-a1.m3u8") + e.uri
		status, seg := fetch(t, h, segPath)
		if status != http.StatusOK {
			t.Fatalf("%s: status %d", segPath, status)
		}
		trafs := parseSegmentTrafs(t, seg)
		if len(trafs) == 0 {
			t.Fatalf("%s: no traf", segPath)
		}
		var max uint64
		for _, tr := range trafs {
			if tr.dur > max {
				max = tr.dur
			}
		}
		// ServeTracks rescales every track to the HLS timescale (90 kHz).
		actual := float64(max) / 90000
		if diff := actual - e.extinf; diff > gridTolerance || diff < -gridTolerance {
			t.Errorf("%s seg %d (%s): EXTINF %.3f but samples last %.3f s (%d ticks, %d trafs)",
				hlsPath, i+1, e.uri, e.extinf, actual, max, len(trafs))
		}

		fmp4Path := "/hlsfmp4/hevc_aac.mp4/" + e.uri
		status, ref := fetch(t, h, fmp4Path)
		if status != http.StatusOK {
			t.Fatalf("%s: status %d", fmp4Path, status)
		}
		if string(ref) != string(seg) {
			t.Errorf("%s: /hls/ and /hlsfmp4/ segment bodies differ (%d vs %d bytes)",
				e.uri, len(seg), len(ref))
		}
	}
}

// TestHLSAutoFMP4GridCorpus pins the grid choice against the container
// actually resolved by hlsContainer (the canonical selector) for every corpus
// fixture:
//   - fMP4 sets: every declared EXTINF matches the sample duration of the
//     segment it names, and the body is byte-identical to /hlsfmp4/'s (same
//     aligned grid), so the /hls/ path cannot drift from the index;
//   - TS sets: the body is MPEG-TS (no moof), i.e. the aligned branch did not
//     leak into the nominal-container path.
//
// This is also the drift pin for the container mirror in
// internal/httpx/bodies.go (hlsSegmentsAligned), which cannot import
// internal/hls.
func TestHLSAutoFMP4GridCorpus(t *testing.T) {
	root := corpusDir(t)
	engine, h := testEngineAndServer(t, root)
	entries, err := os.ReadDir(root)
	if err != nil {
		t.Skipf("corpus not readable: %v", err)
	}
	fmp4Checked, tsChecked := 0, 0
	for _, ent := range entries {
		fixture := ent.Name()
		if ent.IsDir() {
			continue
		}
		indexPath := fmt.Sprintf("/hls/%s/index-v1-a1.m3u8", fixture)
		status, body := fetch(t, h, indexPath)
		if status != http.StatusOK {
			continue // not servable over HLS (or no A/V)
		}
		route, err := httpx.ParseRoute(indexPath)
		if err != nil {
			t.Fatalf("%s: %v", indexPath, err)
		}
		asset, err := engine.LoadAsset(context.Background(), fixture)
		if err != nil {
			t.Fatalf("%s: %v", fixture, err)
		}
		tracks, err := engine.ServeTracks(route, asset)
		if err != nil {
			t.Fatalf("%s: %v", indexPath, err)
		}
		fmp4 := hlsContainer(route, asset, tracks) == hls.ContainerFMP4
		index := parseIndex(t, body)
		for i, e := range index {
			segPath := fmt.Sprintf("/hls/%s/%s", fixture, e.uri)
			status, seg := fetch(t, h, segPath)
			if status != http.StatusOK {
				t.Fatalf("%s: status %d", segPath, status)
			}
			trafs := parseSegmentTrafs(t, seg)
			if !fmp4 {
				if len(trafs) > 0 {
					t.Errorf("%s seg %d: TS container but the body has %d trafs", indexPath, i+1, len(trafs))
				}
				tsChecked++
				continue
			}
			if len(trafs) == 0 {
				t.Errorf("%s seg %d: fMP4 container but the body has no traf", indexPath, i+1)
				continue
			}
			var max uint64
			for _, tr := range trafs {
				if tr.dur > max {
					max = tr.dur
				}
			}
			// ServeTracks rescales every track to the HLS timescale (90 kHz).
			actual := float64(max) / 90000
			if diff := actual - e.extinf; diff > gridTolerance || diff < -gridTolerance {
				t.Errorf("%s seg %d: EXTINF %.3f but samples last %.3f s", indexPath, i+1, e.extinf, actual)
			}
			refPath := fmt.Sprintf("/hlsfmp4/%s/%s", fixture, e.uri)
			status, ref := fetch(t, h, refPath)
			if status != http.StatusOK {
				t.Fatalf("%s: status %d", refPath, status)
			}
			if string(ref) != string(seg) {
				t.Errorf("%s seg %d: /hls/ and /hlsfmp4/ bodies differ (%d vs %d bytes)",
					indexPath, i+1, len(seg), len(ref))
			}
			fmp4Checked++
		}
	}
	if fmp4Checked == 0 || tsChecked == 0 {
		t.Fatalf("coverage: %d fMP4 and %d TS segments checked, want both", fmp4Checked, tsChecked)
	}
	t.Logf("checked %d fMP4 and %d TS segments", fmp4Checked, tsChecked)
}

// testEngineAndServer returns the engine and handler over the same root, so a
// test can ask hlsContainer for the canonical choice and then fetch the bytes.
func testEngineAndServer(t *testing.T, root string) (*httpx.Engine, http.Handler) {
	t.Helper()
	engine, err := httpx.NewEngine(source.DirSource{Root: root}, 4000)
	if err != nil {
		t.Fatalf("NewEngine: %v", err)
	}
	return engine, New(engine, slog.New(slog.NewTextHandler(io.Discard, nil))).Mux()
}
