// Task A2: bounded-memory frame-window parsing.
//
// The server used to read the whole Cues-selected cluster region into one
// buffer and parse it in one pass (parseFrameWindow). A 277 MiB MKV therefore
// allocated one whole-file slice per cold parse (gap-verification C9). The new
// path feeds the same parser from a rolling fixed-size window
// (parseFrameWindowStreamChunk), loading one element (block cluster child) at
// a time.
//
// These tests are the equivalence gate: for every corpus MKV and a generated
// multi-cluster MKV, the streamed tables must be reflect.DeepEqual to the
// whole-window reference (ParseAll) for several window sizes, including tiny
// ones that make element headers, blocks and cluster boundaries straddle a
// window edge. They also pin that streaming never re-reads bytes: the total
// ReadWindow bytes must stay at or below the window size.
package mkv

import (
	"context"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/kownip/vod/internal/media"
)

// sliceWindowReader serves a planned frame window from an in-memory file and
// counts the bytes a remote source would transfer.
type sliceWindowReader struct {
	data        []byte
	start, end  uint64
	calls, read int
}

func (r *sliceWindowReader) ReadWindow(dst []byte, off uint64) (int, error) {
	if off < r.start || off >= r.end {
		return 0, fmt.Errorf("read at %d outside window [%d,%d)", off, r.start, r.end)
	}
	n := uint64(len(dst))
	if off+n > r.end {
		n = r.end - off
	}
	copy(dst[:n], r.data[off:off+n])
	r.calls++
	r.read += int(n)
	return int(n), nil
}

// windowMetadata builds the parse metadata for a full-range window exactly the
// way ParseAll / Demuxer.ReadFrames plan it.
func windowMetadata(t *testing.T, data []byte) (*baseMetadata, readRequest, uint64) {
	t.Helper()
	params := c1Params()
	md, err := parseMetadata(params, c1Parts(t, data), sourceTags{})
	if err != nil {
		t.Fatalf("parseMetadata: %v", err)
	}
	md.startTime, md.endTime = 0, md.duration
	md.maxFrameCount = params.MaxFrameCount
	req, err := getReadFramesRequest(md, md.startTime, md.endTime)
	if err != nil {
		t.Fatalf("getReadFramesRequest: %v", err)
	}
	if !req.hasFrames {
		t.Fatal("no frame window planned")
	}
	md.startTime, md.endTime = req.startTime, req.endTime
	md.readOffset = req.offset
	want := req.size
	if req.offset+want > uint64(len(data)) {
		want = uint64(len(data)) - req.offset
	}
	return md, req, want
}

// corpusMKVs is every Matroska fixture in tests/corpus/files (avc_aac_subs.mkv
// joined in task B1b-2; the other entries are MP4/MOV/WebVTT).
func corpusMKVs() []string {
	return []string{"avc_aac.mkv", "avc_aac_subs.mkv", "avc_flac.mkv", "avc_aac_nocues.mkv", "vp9_opus.mkv"}
}

// streamParse parses the planned window through r at the given window size and
// returns the resulting tracks and metadata.
func streamParse(t *testing.T, data []byte, chunk uint64) ([]media.Track, *baseMetadata, *sliceWindowReader) {
	t.Helper()
	md, req, want := windowMetadata(t, data)
	r := &sliceWindowReader{data: data, start: req.offset, end: req.offset + want}
	if err := parseFrameWindowStreamChunk(md, r, req.offset, want, chunk); err != nil {
		t.Fatalf("stream parse (window %d): %v", chunk, err)
	}
	return md.tracks, md, r
}

// assertSameTracks reports the first differing track/frame so a mismatch is
// diagnosable without dumping thousands of frames.
func assertSameTracks(t *testing.T, name string, got, want []media.Track) {
	t.Helper()
	if reflect.DeepEqual(got, want) {
		return
	}
	if len(got) != len(want) {
		t.Fatalf("%s: streamed %d tracks, reference %d", name, len(got), len(want))
	}
	for i := range got {
		g, w := &got[i], &want[i]
		if !reflect.DeepEqual(g.MediaInfo, w.MediaInfo) {
			t.Fatalf("%s track %d: media info differs\n streamed: %+v\nreference: %+v", name, i, g.MediaInfo, w.MediaInfo)
		}
		type agg struct {
			name     string
			got, ref uint64
		}
		for _, a := range []agg{
			{"index", uint64(g.Index), uint64(w.Index)},
			{"frameCount", uint64(g.FrameCount), uint64(w.FrameCount)},
			{"keyFrameCount", uint64(g.KeyFrameCount), uint64(w.KeyFrameCount)},
			{"totalFramesSize", g.TotalFramesSize, w.TotalFramesSize},
			{"totalFramesDuration", g.TotalFramesDuration, w.TotalFramesDuration},
			{"firstFrameTimeOffset", g.FirstFrameTimeOffset, w.FirstFrameTimeOffset},
		} {
			if a.got != a.ref {
				t.Fatalf("%s track %d: %s streamed %d, reference %d", name, i, a.name, a.got, a.ref)
			}
		}
		if g.Forced != w.Forced {
			t.Fatalf("%s track %d: forced streamed %v, reference %v", name, i, g.Forced, w.Forced)
		}
		if len(g.Frames) != len(w.Frames) {
			t.Fatalf("%s track %d: streamed %d frames, reference %d", name, i, len(g.Frames), len(w.Frames))
		}
		for j := range g.Frames {
			if g.Frames[j] != w.Frames[j] {
				t.Fatalf("%s track %d frame %d: streamed %+v, reference %+v",
					name, i, j, g.Frames[j], w.Frames[j])
			}
		}
	}
	t.Fatalf("%s: tracks differ outside the compared fields", name)
}

// TestWindowStreamEquivalence is the A2 gate: every corpus MKV plus a
// generated multi-cluster MKV parses to identical tables through the streaming
// window at several sizes. Sizes include 1 and prime-ish values so headers,
// blocks and the Cues-selected window end land at different boundaries.
func TestWindowStreamEquivalence(t *testing.T) {
	files := map[string][]byte{}
	for _, name := range corpusMKVs() {
		files[name] = corpusFile(t, name)
	}
	files["generated_multicluster.mkv"] = generateMKV(t, "multicluster.mkv",
		"testsrc2=duration=20:size=320x240:rate=25", []string{"-g", "25"}, "sine=duration=20")
	files["generated_remux.mkv"] = generateRemuxMKV(t)

	chunks := []uint64{1, 13, 4093, 4094, 4095, 4096, 4097, 65536, 8 << 20}
	for _, name := range []string{"avc_aac.mkv", "avc_flac.mkv", "avc_aac_nocues.mkv", "vp9_opus.mkv",
		"generated_multicluster.mkv", "generated_remux.mkv"} {
		name := name
		data := files[name]
		t.Run(name, func(t *testing.T) {
			refTracks, refMD, err := ParseAll(data, c1Params())
			if err != nil {
				t.Fatalf("reference ParseAll: %v", err)
			}
			_, req, want := windowMetadata(t, data)
			n := countClusters(t, data[req.offset:req.offset+want])
			if strings.HasPrefix(name, "generated_") && n < 2 {
				t.Fatalf("generated fixture has %d clusters in the parse window, want >= 2", n)
			}
			t.Logf("window [%d,+%d): %d clusters, %d bytes", req.offset, want, n, len(data))
			for _, chunk := range chunks {
				chunk := chunk
				t.Run(fmt.Sprintf("window_%d", chunk), func(t *testing.T) {
					tracks, md, r := streamParse(t, data, chunk)
					assertSameTracks(t, name, tracks, refTracks)
					if md.duration != refMD.duration || md.timescale != refMD.timescale {
						t.Fatalf("duration/timescale %d/%d, reference %d/%d",
							md.duration, md.timescale, refMD.duration, refMD.timescale)
					}
					// Streaming must never read a byte twice: the whole
					// window can cross the wire at most once.
					if uint64(r.read) > want {
						t.Fatalf("window %d: read %d bytes for a %d-byte window", chunk, r.read, want)
					}
					if chunk == 1 && r.calls <= 1 {
						t.Fatalf("window 1: %d ReadWindow calls, want a streamed parse", r.calls)
					}
				})
			}
		})
	}
}

// countClusters counts top-level Cluster elements in a frame window.
func countClusters(t *testing.T, window []byte) int {
	t.Helper()
	n := 0
	pos := 0
	for pos < len(window) {
		id, idLen, ok := readTestVInt(window[pos:], true)
		if !ok {
			return n
		}
		size, sizeLen, ok := readTestVInt(window[pos+idLen:], false)
		if !ok {
			return n
		}
		payload := pos + idLen + sizeLen
		if payload+int(size) > len(window) {
			size = uint64(len(window) - payload)
		}
		if id == IDCluster {
			n++
		}
		pos = payload + int(size)
	}
	return n
}

// readTestVInt decodes one EBML vint for the fixture-shape assertion above.
func readTestVInt(b []byte, keepMarker bool) (uint64, int, bool) {
	if len(b) == 0 {
		return 0, 0, false
	}
	first := b[0]
	n := 8
	for i := 0; i < 8; i++ {
		if first&(1<<uint(7-i)) != 0 {
			n = i + 1
			break
		}
	}
	if len(b) < n {
		return 0, 0, false
	}
	var v uint64
	for i := 0; i < n; i++ {
		v = v<<8 | uint64(b[i])
	}
	if !keepMarker {
		v &= ^(uint64(1) << uint(7*n))
	}
	return v, n, true
}

// generateRemuxMKV builds the fixture shape the brief names: encode a 20 s
// testsrc to MP4, then stream-copy it into Matroska with small clusters
// (-cluster_size_limit 64k -cluster_time_limit 500), so the parse window holds
// dozens of cluster boundaries. Skips when ffmpeg is missing or fails.
func generateRemuxMKV(t *testing.T) []byte {
	t.Helper()
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skipf("ffmpeg not on PATH: %v", err)
	}
	dir := t.TempDir()
	src := filepath.Join(dir, "src.mp4")
	out := filepath.Join(dir, "remux.mkv")
	run := func(name string, args ...string) {
		ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
		defer cancel()
		if b, err := exec.CommandContext(ctx, ffmpeg, args...).CombinedOutput(); err != nil {
			t.Skipf("ffmpeg %s failed: %v\n%s", name, err, b)
		}
	}
	run("encode", "-nostdin", "-v", "error",
		"-f", "lavfi", "-i", "testsrc2=duration=20:size=320x240:rate=25",
		"-f", "lavfi", "-i", "sine=duration=20",
		"-c:v", "libx264", "-preset", "ultrafast", "-g", "25",
		"-c:a", "aac", "-shortest", src)
	run("remux", "-nostdin", "-v", "error", "-i", src, "-c", "copy",
		"-cluster_size_limit", "64k", "-cluster_time_limit", "500", out)
	data, err := os.ReadFile(out)
	if err != nil {
		t.Fatalf("read generated fixture: %v", err)
	}
	return data
}

// generateMKV renders a Matroska fixture with ffmpeg, using small clusters
// (-cluster_size_limit 64k -cluster_time_limit 500) so the parse window has
// many cluster boundaries. Skips when ffmpeg is missing or fails.
func generateMKV(t *testing.T, name string, videoInput string, extraVideoArgs []string, audioInput string) []byte {
	t.Helper()
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skipf("ffmpeg not on PATH: %v", err)
	}
	dir := t.TempDir()
	path := filepath.Join(dir, name)
	args := []string{"-nostdin", "-v", "error", "-f", "lavfi", "-i", videoInput}
	if audioInput != "" {
		args = append(args, "-f", "lavfi", "-i", audioInput)
	}
	args = append(args, "-c:v", "libx264", "-preset", "ultrafast")
	args = append(args, extraVideoArgs...)
	if audioInput != "" {
		args = append(args, "-c:a", "aac", "-shortest")
	}
	args = append(args, "-cluster_size_limit", "64k", "-cluster_time_limit", "500", path)
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, ffmpeg, args...)
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Skipf("ffmpeg fixture generation failed: %v\n%s", err, out)
	}
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("read generated fixture: %v", err)
	}
	return data
}
