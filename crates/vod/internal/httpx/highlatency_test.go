// Test-plan #12: high-latency load cost model.
//
// A real source (WebDAV, S3 range GETs) charges latency per ReadAt, not per
// byte. These tests therefore assert the NUMBER of ReadAt calls (and the bytes
// they move) instead of wall time: every File handed out by costSource is a
// CountingSource File wrapped with a per-ReadAt cost model, and nothing
// sleeps. The one timing assertion (concurrent coalescing) uses SlowSource.
//
// Budgets are the numbers measured on 2026-10-22 for every corpus MP4/MKV and
// the .mov, pinned with ~25% headroom (budget = ceil(measured*5/4)):
//
//	Probe:
//	  all MP4/MOV      2 calls, 65 536-82 959 bytes   (faststart: 1 call, 65 536)
//	  avc_aac_movtext  9 calls, 78 682 bytes (head + moov + 7 coalesced text
//	                   sample spans; the mdat is never read; B1c)
//	  avc_aac.mkv      3 calls, 3 202 021 bytes == file size
//	  avc_flac.mkv     3 calls, 3 163 796 bytes == file size
//	  vp9_opus.mkv     3 calls, 667 087 bytes == file size
//	  avc_aac_nocues   2 calls, 3 203 094 bytes == file size (G6: full scan)
//	  avc_aac_subs     3 calls, 3 203 415 bytes == file size (the cue payloads
//	                   are captured from the frame window, B1c)
//	Cold master/manifest:
//	  MP4/MOV          1-2 calls, same bytes as Probe (mov_text: 13 calls,
//	                   78 690 bytes; still no mdat byte)
//	  MKV              3 calls, file size + 65 536 (the head read is not
//	                   memoised on the serving path; Probe memoises it)
//	  nocues           2 calls, file size (the head is reused as the window
//	                   prefix on the full-segment scan)
//	  avc_aac_subs     3 calls, file size + 407 (the cue payloads come from
//	                   the window parse; only the head overlap is re-read)
//	  vp9 over HLS     400 after the same parse as the DASH cell
//	Warm manifest (same engine): 0 ReadAt, 0 Open.
//	Warm segment after the load: 1 span read, 0 Open (both tracks share one
//	interleaved span).
//	Index-backed warm MJV manifest: 0 ReadAt, 1 Open (Version only).
//	SlowSource (1 ms/ReadAt) 20 concurrent cold manifests: 4.7 ms vs 4.4 ms
//	for one load, 1 load.
//
// Mutation check (run in a scratch copy of the tree): doubling the MKV frame
// window read in parseMKVAsset trips the avc_aac.mkv cold-master byte budget
// (2x3.2 MB > 4.08 MB) and the call budget; a second Source.Open per request
// trips the zero-extra-opens assertion. See the task report for the output.
package httpx_test

import (
	"context"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/source/sourcetest"
)

// costModel charges a fixed round-trip latency per ReadAt plus a transfer
// time per byte. It is a counting model only: tests never sleep on it.
type costModel struct {
	perCall time.Duration
	perByte time.Duration
}

// remoteModel approximates a WebDAV/range-GET source: 20 ms per call at
// 20 MB/s. The modelled cost is logged next to the raw counts so a budget
// change is easy to read; assertions use the counts, not the cost.
var remoteModel = costModel{perCall: 20 * time.Millisecond, perByte: time.Second / 20_000_000}

// costSource wraps a CountingSource and charges the model for every ReadAt
// that actually crosses the wire. Reads served by the engine's in-memory
// memoisation never reach it, so the model sees what a remote source would.
type costSource struct {
	*sourcetest.CountingSource
	model costModel
	cost  atomic.Int64 // nanoseconds
}

func newCostSource(src source.Source) *costSource {
	return &costSource{CountingSource: sourcetest.NewCountingSource(src), model: remoteModel}
}

func (s *costSource) Open(ctx context.Context, id string) (source.File, error) {
	f, err := s.CountingSource.Open(ctx, id)
	if err != nil {
		return nil, err
	}
	return &costFile{File: f, src: s}, nil
}

func (s *costSource) Reset() {
	s.CountingSource.Reset()
	s.cost.Store(0)
}

func (s *costSource) Cost() time.Duration { return time.Duration(s.cost.Load()) }

type costFile struct {
	source.File
	src *costSource
}

func (f *costFile) ReadAt(p []byte, off int64) (int, error) {
	n, err := f.File.ReadAt(p, off)
	f.src.cost.Add(int64(f.src.model.perCall) + int64(f.src.model.perByte)*int64(n))
	return n, err
}

// budget is the pinned allowance: the measured value plus ~25% (rounded up).
func budget(measured int64) int64 { return (measured*5 + 3) / 4 }

// cell is one protocol location for a corpus file. coldCalls/coldBytes are
// the measured cost of the first (cold) master/manifest request.
type cell struct {
	proto     string // "hls", "hlsfmp4", "dash"
	master    string
	segment   string
	status    int
	coldCalls int64
	coldBytes int64
}

// profile is one corpus file: its Probe measurements plus one cell per
// protocol location (a non-200 cell pins the fail-fast read budget).
type profile struct {
	name       string
	sizeBytes  int64
	probeCalls int64
	probeBytes int64
	probeErr   string // expected error substring; empty on success
	avTracks   int    // A/V track count, the per-segment span-read ceiling
	cells      []cell
}

func masterURI(proto, name string) string {
	if proto == "dash" {
		return "/dash/" + name + "/manifest.mpd"
	}
	return "/" + proto + "/" + name + "/master.m3u8"
}

func cellFor(proto, name, segment string, status int, calls, bytes int64) cell {
	c := cell{proto: proto, master: masterURI(proto, name), status: status, coldCalls: calls, coldBytes: bytes}
	if segment != "" {
		c.segment = "/" + proto + "/" + name + "/" + segment
	}
	return c
}

// profiles enumerates every corpus MP4/MKV and the .mov (subs_en.vtt is not
// an A/V container). Statuses come from testdata/snapshots/index.json; the
// measured numbers are the run recorded in the file comment.
func profiles() []profile {
	fmp4Segment := "fragment-1-v1-x3.m4s"
	webmSegment := "fragment-1-v1-x3.webm"
	all200 := func(name string, size, calls, bytes int64, av int, dashSeg string) profile {
		return profile{
			name: name, sizeBytes: size, probeCalls: calls, probeBytes: bytes, avTracks: av,
			cells: []cell{
				cellFor("hls", name, "seg-1-v1-a1.ts", http.StatusOK, calls, bytes),
				cellFor("hlsfmp4", name, "seg-1-v1-a1.m4s", http.StatusOK, calls, bytes),
				cellFor("dash", name, dashSeg, http.StatusOK, calls, bytes),
			},
		}
	}
	mkv200 := func(name string, size int64, av int) profile {
		cold := size + 65536
		return profile{
			name: name, sizeBytes: size, probeCalls: 3, probeBytes: size, avTracks: av,
			cells: []cell{
				cellFor("hls", name, "seg-1-v1-a1.ts", http.StatusOK, 3, cold),
				cellFor("hlsfmp4", name, "seg-1-v1-a1.m4s", http.StatusOK, 3, cold),
				cellFor("dash", name, fmp4Segment, http.StatusOK, 3, cold),
			},
		}
	}
	return []profile{
		all200("avc_aac.mp4", 3206152, 2, 77306, 2, fmp4Segment),
		all200("avc_aac_2audio.mp4", 3352043, 2, 79415, 3, fmp4Segment),
		all200("avc_aac_allkey.mp4", 4855725, 2, 77241, 2, fmp4Segment),
		all200("avc_aac_faststart.mp4", 3206152, 1, 65536, 2, fmp4Segment),
		// Embedded mov_text subtitles (task B1c): the parse reads the head and
		// moov, then the text samples coalesced into 7 spans (contiguous or
		// within 64 KiB); it never touches the mdat.
		{
			name: "avc_aac_movtext.mp4", sizeBytes: 3207642,
			probeCalls: 9, probeBytes: 78682, avTracks: 2,
			cells: []cell{
				cellFor("hls", "avc_aac_movtext.mp4", "seg-1-v1-a1.ts", http.StatusOK, 13, 78690),
				cellFor("hlsfmp4", "avc_aac_movtext.mp4", "seg-1-v1-a1.m4s", http.StatusOK, 13, 78690),
				cellFor("dash", "avc_aac_movtext.mp4", fmp4Segment, http.StatusOK, 13, 78690),
			},
		},
		all200("avc_aac_negcts.mp4", 1369685, 2, 79959, 2, fmp4Segment),
		all200("avc_aac_vfr.mp4", 2953915, 2, 76646, 2, fmp4Segment),
		all200("avc_ac3.mp4", 3295895, 2, 71521, 2, fmp4Segment),
		all200("hevc_aac.mp4", 1037009, 2, 82959, 2, fmp4Segment),
		all200("tiny_3s.mp4", 268855, 2, 68600, 2, fmp4Segment),
		all200("bunny_qt.mov", 2977299, 2, 74564, 2, fmp4Segment),
		mkv200("avc_aac.mkv", 3202021, 2),
		mkv200("avc_flac.mkv", 3163796, 2),
		// Embedded text subtitles (task B1b-2): the cold parse additionally
		// reads and converts the cue payloads, so its budget is measured and
		// pinned separately from mkv200.
		{
			name: "avc_aac_subs.mkv", sizeBytes: 3203415,
			probeCalls: 3, probeBytes: 3203415, avTracks: 2,
			cells: []cell{
				cellFor("hls", "avc_aac_subs.mkv", "seg-1-v1-a1.ts", http.StatusOK, 3, 3203822),
				cellFor("hlsfmp4", "avc_aac_subs.mkv", "seg-1-v1-a1.m4s", http.StatusOK, 3, 3203822),
				cellFor("dash", "avc_aac_subs.mkv", fmp4Segment, http.StatusOK, 3, 3203822),
			},
		},
		// vp9 over an MP4: both HLS locations refuse VP9 (400) after the
		// same cold parse; DASH WebM serves it.
		{
			name: "vp9_opus.mp4", sizeBytes: 693705, probeCalls: 2, probeBytes: 76461, avTracks: 2,
			cells: []cell{
				cellFor("hls", "vp9_opus.mp4", "", http.StatusBadRequest, 2, 76461),
				cellFor("hlsfmp4", "vp9_opus.mp4", "", http.StatusBadRequest, 2, 76461),
				cellFor("dash", "vp9_opus.mp4", webmSegment, http.StatusOK, 2, 76461),
			},
		},
		// vp9 over an MKV: both HLS locations refuse VP9 (400) after the
		// same cold parse; DASH WebM serves it.
		{
			name: "vp9_opus.mkv", sizeBytes: 667087, probeCalls: 3, probeBytes: 667087, avTracks: 2,
			cells: []cell{
				cellFor("hls", "vp9_opus.mkv", "", http.StatusBadRequest, 3, 731963),
				cellFor("hlsfmp4", "vp9_opus.mkv", "", http.StatusBadRequest, 3, 731963),
				cellFor("dash", "vp9_opus.mkv", webmSegment, http.StatusOK, 3, 731963),
			},
		},
		// No Cues / no Duration (backlog G6): the full Segment payload is
		// read, but the head is reused for the window prefix, so the cold
		// cost is exactly one file in 2 ReadAt calls.
		{
			name: "avc_aac_nocues.mkv", sizeBytes: 3203094, probeCalls: 2, probeBytes: 3203094, avTracks: 2,
			cells: []cell{
				cellFor("hls", "avc_aac_nocues.mkv", "seg-1-v1-a1.ts", http.StatusOK, 2, 3203094),
				cellFor("hlsfmp4", "avc_aac_nocues.mkv", "seg-1-v1-a1.m4s", http.StatusOK, 2, 3203094),
				cellFor("dash", "avc_aac_nocues.mkv", fmp4Segment, http.StatusOK, 2, 3203094),
			},
		},
	}
}

// costGet requests uri with a cancelable context: the handler's lease is
// released when the request context ends, so Close never blocks.
func costGet(h http.Handler, uri string) *httptest.ResponseRecorder {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "http://vod.test"+uri, nil).WithContext(ctx))
	return rec
}

func corpusFile(t *testing.T, dir, name string) int64 {
	t.Helper()
	fi, err := os.Stat(filepath.Join(dir, name))
	if err != nil {
		if os.Getenv("VOD_ALLOW_NO_CORPUS") == "1" {
			t.Skipf("corpus file missing: %v", err)
		}
		t.Fatal(err)
	}
	return fi.Size()
}

// costEngine builds an engine over a costSource and closes it when the test
// (or subtest) ends, so a failing assertion never leaks a held File.
func costEngine(t *testing.T, dir string) (*httpx.Engine, *costSource, http.Handler) {
	t.Helper()
	cs := newCostSource(source.DirSource{Root: dir})
	e := sourceEngine(t, cs)
	t.Cleanup(func() { _ = e.Close() })
	return e, cs, sourceMux(e)
}

// TestHighLatencyProbeManifestSegment covers (a) Probe, (b) the cold
// master/manifest budget plus zero extra Opens for a second manifest and a
// segment, and (c) the segment's span reads after the first load.
func TestHighLatencyProbeManifestSegment(t *testing.T) {
	dir := sourceCorpus(t)
	for _, p := range profiles() {
		p := p
		size := corpusFile(t, dir, p.name)
		if size != p.sizeBytes {
			t.Fatalf("%s: size %d, table was pinned at %d (corpus changed; remeasure)", p.name, size, p.sizeBytes)
		}
		t.Run(p.name, func(t *testing.T) {
			// (a) Probe: one uncached parse, no serving cache.
			e, cs, _ := costEngine(t, dir)
			asset, _, err := e.ProbeAsset(context.Background(), p.name)
			calls, bytes := cs.ReadAtCalls(), cs.BytesRead()
			t.Logf("probe calls=%d (budget %d) bytes=%d (budget %d) cost=%v err=%v",
				calls, budget(p.probeCalls), bytes, budget(p.probeBytes), cs.Cost(), err)
			if p.probeErr != "" {
				if err == nil || !strings.Contains(err.Error(), p.probeErr) {
					t.Fatalf("Probe error = %v, want one containing %q", err, p.probeErr)
				}
			} else if err != nil {
				t.Fatalf("Probe: %v", err)
			}
			if asset != nil {
				av := 0
				for _, tr := range asset.Tracks {
					if tr.MediaInfo.MediaType == media.MediaTypeVideo ||
						tr.MediaInfo.MediaType == media.MediaTypeAudio {
						av++
					}
				}
				if av != p.avTracks {
					t.Fatalf("Probe tracks: %d A/V, table says %d", av, p.avTracks)
				}
			}
			if calls > budget(p.probeCalls) {
				t.Errorf("Probe: %d ReadAt calls, budget %d", calls, budget(p.probeCalls))
			}
			if bytes > budget(p.probeBytes) {
				t.Errorf("Probe: %d bytes, budget %d", bytes, budget(p.probeBytes))
			}
			// (a) an MKV probe must not read more bytes than the file holds
			// (the subtitle payloads are captured from the window, task B1c).
			if strings.HasSuffix(p.name, ".mkv") && bytes > size {
				t.Errorf("MKV probe read %d bytes > file size %d", bytes, size)
			}

			// (b) cold master/manifest.
			for _, c := range p.cells {
				c := c
				t.Run(c.proto, func(t *testing.T) {
					_, cs, h := costEngine(t, dir)
					rec := costGet(h, c.master)
					calls, bytes, opens := cs.ReadAtCalls(), cs.BytesRead(), cs.OpenCalls()
					t.Logf("cold calls=%d (budget %d) bytes=%d (budget %d) opens=%d status=%d cost=%v",
						calls, budget(c.coldCalls), bytes, budget(c.coldBytes), opens, rec.Code, cs.Cost())
					if rec.Code != c.status {
						t.Fatalf("cold status %d, want %d: %s", rec.Code, c.status, rec.Body.String())
					}
					if calls > budget(c.coldCalls) {
						t.Errorf("cold master: %d ReadAt calls, budget %d", calls, budget(c.coldCalls))
					}
					if bytes > budget(c.coldBytes) {
						t.Errorf("cold master: %d bytes, budget %d", bytes, budget(c.coldBytes))
					}
					if opens != 1 {
						t.Errorf("cold master: %d Source.Open calls, want exactly 1", opens)
					}
					if c.status != http.StatusOK {
						return
					}

					// (b) A second manifest and a segment on the same item
					// must reuse the held File: zero extra Opens, and the
					// manifest read costs nothing at all.
					cs.Reset()
					if rec := costGet(h, c.master); rec.Code != http.StatusOK {
						t.Fatalf("second manifest: status %d", rec.Code)
					}
					warmCalls, warmBytes, warmOpens := cs.ReadAtCalls(), cs.BytesRead(), cs.OpenCalls()
					t.Logf("warm manifest calls=%d bytes=%d opens=%d", warmCalls, warmBytes, warmOpens)
					if warmOpens != 0 {
						t.Errorf("second manifest: %d extra Source.Open calls, want 0 (held File)", warmOpens)
					}
					if warmCalls != 0 || warmBytes != 0 {
						t.Errorf("warm manifest read %d calls/%d bytes from the source, want 0", warmCalls, warmBytes)
					}

					// (c) The segment reads one span per track at most, and
					// opens nothing.
					cs.Reset()
					seg := costGet(h, c.segment)
					segCalls, segOpens := cs.ReadAtCalls(), cs.OpenCalls()
					t.Logf("segment calls=%d bytes=%d opens=%d status=%d cost=%v",
						segCalls, cs.BytesRead(), segOpens, seg.Code, cs.Cost())
					if seg.Code != http.StatusOK {
						t.Fatalf("segment %s: status %d", c.segment, seg.Code)
					}
					if segOpens != 0 {
						t.Errorf("segment: %d Source.Open calls, want 0 (held File)", segOpens)
					}
					if segCalls < 1 {
						t.Errorf("segment: no span read at all; want 1 span for this item")
					}
					if segCalls > int64(p.avTracks) {
						t.Errorf("segment: %d span reads, want at most 1 per A/V track (%d)", segCalls, p.avTracks)
					}
				})
			}
		})
	}
}

// TestHighLatencyIndexWarm covers (d): with the persistent MKV index a warm
// master costs at most 2 ReadAt calls (head only). Measured: 0 calls, 1 Open
// (the index lookup precedes the head read; the Open exists to read Version).
// Every MKV is indexable, including a Cues-less/Duration-less one (G6).
func TestHighLatencyIndexWarm(t *testing.T) {
	dir := sourceCorpus(t)
	cases := []struct {
		name   string
		master string
		status int
		hits   uint64
		misses uint64
	}{
		{"avc_aac.mkv", "/hls/avc_aac.mkv/master.m3u8", http.StatusOK, 1, 0},
		{"avc_flac.mkv", "/hls/avc_flac.mkv/master.m3u8", http.StatusOK, 1, 0},
		{"avc_aac_subs.mkv", "/hls/avc_aac_subs.mkv/master.m3u8", http.StatusOK, 1, 0},
		{"vp9_opus.mkv", "/dash/vp9_opus.mkv/manifest.mpd", http.StatusOK, 1, 0},
		{"avc_aac_nocues.mkv", "/hls/avc_aac_nocues.mkv/master.m3u8", http.StatusOK, 1, 0},
	}
	for _, tc := range cases {
		tc := tc
		t.Run(tc.name, func(t *testing.T) {
			st := newIndexStore(t, indexDB(t))

			// Cold engine populates the store (Probe is the uncached parse
			// path; its index write runs off the response path).
			e1, _ := engineWith(t, dir, st)
			_, _, perr := e1.ProbeAsset(context.Background(), tc.name)
			e1.FlushIndexWrites()
			_ = e1.Close()

			// A fresh engine over the SAME database: the manifest must be
			// served from the index without touching the cluster data.
			cs := newCostSource(source.DirSource{Root: dir})
			e2, err := httpx.NewEngine(cs, 4000)
			if err != nil {
				t.Fatal(err)
			}
			e2.SetIndexStore(st)
			h := sourceMux(e2)
			rec := costGet(h, tc.master)
			hits, misses := e2.IndexStats()
			calls, bytes := cs.ReadAtCalls(), cs.BytesRead()
			t.Logf("cold probe err=%v; warm status=%d calls=%d bytes=%d opens=%d hits=%d misses=%d cost=%v",
				perr, rec.Code, calls, bytes, cs.OpenCalls(), hits, misses, cs.Cost())
			if rec.Code != tc.status {
				t.Fatalf("warm status %d, want %d: %s", rec.Code, tc.status, rec.Body.String())
			}
			if hits != tc.hits || misses != tc.misses {
				t.Errorf("index hits/misses = %d/%d, want %d/%d", hits, misses, tc.hits, tc.misses)
			}
			if calls > 2 {
				t.Errorf("warm index manifest: %d ReadAt calls, budget 2 (head only)", calls)
			}
			if bytes > 2*65536 {
				t.Errorf("warm index manifest: %d bytes, budget 131072 (head only)", bytes)
			}
			_ = e2.Close()
		})
	}
}

// TestHighLatencyConcurrentSlowSource covers (e): single-flight coalescing.
// With 1 ms per ReadAt, 20 concurrent cold master requests must finish in
// about the time of one load, not 20. Measured 4.7 ms vs 4.4 ms, 1 load.
func TestHighLatencyConcurrentSlowSource(t *testing.T) {
	dir := sourceCorpus(t)
	const name = "avc_aac.mkv"
	uri := "/hls/" + name + "/master.m3u8"

	single := func() time.Duration {
		src := sourcetest.SlowSource{Source: source.DirSource{Root: dir}, Delay: time.Millisecond}
		e := sourceEngine(t, src)
		defer e.Close()
		h := sourceMux(e)
		start := time.Now()
		if rec := costGet(h, uri); rec.Code != http.StatusOK {
			t.Fatalf("single cold master: status %d", rec.Code)
		}
		return time.Since(start)
	}()

	src := sourcetest.SlowSource{Source: source.DirSource{Root: dir}, Delay: time.Millisecond}
	e := sourceEngine(t, src)
	defer e.Close()
	h := sourceMux(e)
	start := time.Now()
	var wg sync.WaitGroup
	for i := 0; i < 20; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			if rec := costGet(h, uri); rec.Code != http.StatusOK {
				t.Errorf("concurrent cold master: status %d", rec.Code)
			}
		}()
	}
	wg.Wait()
	total := time.Since(start)
	t.Logf("single load %v; 20 concurrent cold manifests %v (%.1fx); loads=%d",
		single, total, float64(total)/float64(single), e.LoadCount())
	if total >= 5*single {
		t.Errorf("20 concurrent cold manifests took %v, more than 5x one load (%v): requests did not coalesce", total, single)
	}
	if loads := e.LoadCount(); loads != 1 {
		t.Errorf("loads = %d, want 1 (single-flight must share one cold load)", loads)
	}
}
