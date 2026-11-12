package vod_test

// B6 end-to-end gate, TG2 to TG6 (docs/plans/b6-transcoding.md §9), driven
// through the public API with a real ffmpeg. Every test name contains
// "Transcode" so `go test -run Transcode` selects exactly this suite.
//
// The gate uses two corpus fixtures and two grids:
//
//   - avc_aac_pgs.mkv (16 s, 1920x1080, 25 fps) for TG2, on the default 4 s
//     grid so the caption that starts at 2.5 s begins inside segment 1 and the
//     recorded 3.5 s probe point sits inside its window. A seek into a segment
//     whose caption started earlier would lose it (§10, accepted v1 limit).
//   - avc_aac.mp4 (12 s, 640x360, 30 fps) for TG3, TG5 and TG6 on a 1 s grid,
//     which gives N=12 segments: K in {0, 3, N-1} is three distinct segments,
//     N/2 is a second viewer's start, and TG6 can fetch segments 2..6.
//
// No measurement is relaxed: when a number disagrees with the plan the test
// fails and the report carries the measured value.

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"log/slog"
	"math"
	"math/rand"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/vod"
)

const (
	// tcPGSFixture is the PGS burn-in source (T7).
	tcPGSFixture = "avc_aac_pgs.mkv"
	// tcAVFixture is the A/V source for the seek, shared-viewer and pause tests.
	tcAVFixture = "avc_aac.mp4"
	// tcBaseOffsetMS is the constant output timestamp offset (plan D4): the
	// first frame of segment k is at 10 s + k*D.
	tcBaseOffsetMS = 10000
	// tcAVGridMS is the engine grid for TG3/TG5/TG6: 12 s / 1 s = 12 segments.
	tcAVGridMS = 1000
	// tcAVWidth and tcAVHeight are the source geometry of tcAVFixture.
	tcAVWidth, tcAVHeight = 640, 360
	// tcAVMaxHeight is the transcode height for TG3/TG5/TG6 (a real downscale).
	tcAVMaxHeight = 240
	// tcPGSMaxHeight is the transcode height for TG2: 1080 -> 720.
	tcPGSMaxHeight = 720
	// The bbox of the PGS caption on the 1920x1080 canvas (T7).
	tcPGSBoxX, tcPGSBoxY, tcPGSBoxW, tcPGSBoxH = 760, 900, 400, 80
	// tcPGSFPS is the fixture's frame rate.
	tcPGSFPS = 25.0
)

// tcToken builds the canonical -q token for the tests: qh<H>r0 (default bitrate
// for the output height), plus b1 when a PGS subtitle is burned in.
func tcToken(maxHeight int, burn bool) string {
	tok := fmt.Sprintf("qh%dr0", maxHeight)
	if burn {
		tok += "b1"
	}
	return tok
}

// tcSegURL is a transcoded segment URL, selecting video 1 and audio 1 (D13
// makes the selection explicit). k is the zero-based grid position.
func tcSegURL(id string, k int, token string) string {
	return fmt.Sprintf("/hls/%s/seg-%d-v1-a1-%s.ts", id, k+1, token)
}

func tcIndexURL(id, token string) string {
	return fmt.Sprintf("/hls/%s/index-v1-a1-%s.m3u8", id, token)
}

// tcFFmpeg returns the ffmpeg path or skips. This is the one allowed skip
// (check-transcode fails instead of skipping).
func tcFFmpeg(t *testing.T) string {
	t.Helper()
	path, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH; the transcode gate needs it")
	}
	return path
}

// tcFFprobe is mandatory: ffprobe ships with ffmpeg and every media assertion
// uses it, so a missing ffprobe is an environment error, not a skip.
func tcFFprobe(t *testing.T) string {
	t.Helper()
	path, err := exec.LookPath("ffprobe")
	if err != nil {
		t.Fatalf("ffprobe not on PATH (it ships with ffmpeg); the transcode gate needs it")
	}
	return path
}

// tcCorpus resolves the corpus symlink and fails when a needed fixture is
// missing: a silently absent corpus would turn the gate into a no-op.
func tcCorpus(t *testing.T) string {
	t.Helper()
	dir, err := filepath.Abs(filepath.Join("..", "corpus", "files"))
	if err != nil {
		t.Fatal(err)
	}
	for _, name := range []string{tcPGSFixture, tcAVFixture} {
		if _, err := os.Stat(filepath.Join(dir, name)); err != nil {
			t.Fatalf("corpus fixture %s: %v (run: make -C tests corpus)", name, err)
		}
	}
	return dir
}

// tcRun runs a tool and returns stdout, failing with stderr on a non-zero exit.
func tcRun(t *testing.T, tool string, args ...string) []byte {
	t.Helper()
	cmd := exec.Command(tool, args...)
	var stderr bytes.Buffer
	cmd.Stderr = &stderr
	out, err := cmd.Output()
	if err != nil {
		t.Fatalf("%s %v: %v: %s", tool, args, err, stderr.String())
	}
	return out
}

// tcEventLog records the transcode events a test's engine emitted.
type tcEventLog struct {
	mu     sync.Mutex
	events []vod.TranscodeEvent
}

func (l *tcEventLog) hook(ev vod.TranscodeEvent) {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.events = append(l.events, ev)
}

func (l *tcEventLog) snapshot() []vod.TranscodeEvent {
	l.mu.Lock()
	defer l.mu.Unlock()
	return append([]vod.TranscodeEvent(nil), l.events...)
}

// counts returns how many start and end events each RunID has.
func (l *tcEventLog) counts() (starts, ends map[uint64]int) {
	starts, ends = map[uint64]int{}, map[uint64]int{}
	for _, ev := range l.snapshot() {
		switch ev.Kind {
		case "start":
			starts[ev.RunID]++
		case "end":
			ends[ev.RunID]++
		}
	}
	return starts, ends
}

// live is the number of runs that have started and not ended yet.
func (l *tcEventLog) live() int {
	starts, ends := l.counts()
	return len(starts) - len(ends)
}

// countKind counts events of one Kind, optionally with a Reason.
func (l *tcEventLog) countKind(kind, reason string) int {
	n := 0
	for _, ev := range l.snapshot() {
		if ev.Kind == kind && (reason == "" || ev.Reason == reason) {
			n++
		}
	}
	return n
}

// tcRig is one Engine plus its event log and a Close that is safe to call both
// explicitly (for the after-Close assertions) and from cleanup.
//
// Requests go over a real HTTP server, not httptest.NewRecorder: the engine
// releases a request's metadata lease from context.AfterFunc, so a request
// built on context.Background() would leak the lease and make Close wait out
// its timeout. A real server cancels the request context when the handler
// returns, exactly as production does.
type tcRig struct {
	t      *testing.T
	srv    *httptest.Server
	client *http.Client
	engine *vod.Engine
	log    *tcEventLog
	closed bool
}

// tryFetch performs one GET with ctx. A transport error (a cancelled seek) is
// returned to the caller instead of failing the test.
func (r *tcRig) tryFetch(ctx context.Context, path string) (int, []byte, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, r.srv.URL+path, nil)
	if err != nil {
		return 0, nil, err
	}
	resp, err := r.client.Do(req)
	if err != nil {
		return 0, nil, err
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(resp.Body)
	return resp.StatusCode, body, err
}

func (r *tcRig) fetch(path string) (int, []byte) {
	code, body, err := r.tryFetch(context.Background(), path)
	if err != nil {
		r.t.Fatalf("GET %s: %v", path, err)
	}
	return code, body
}

func (r *tcRig) mustFetch(t *testing.T, path string) []byte {
	t.Helper()
	code, body := r.fetch(path)
	if code != http.StatusOK {
		t.Fatalf("GET %s = %d: %s", path, code, body)
	}
	if len(body) == 0 {
		t.Fatalf("GET %s returned an empty body", path)
	}
	return body
}

func (r *tcRig) Close(t *testing.T) {
	t.Helper()
	if r.closed {
		return
	}
	r.closed = true
	if err := r.engine.Close(); err != nil {
		t.Errorf("Close: %v", err)
	}
	r.srv.Close()
}

// tcNewRig builds an engine over the corpus with transcoding on. The zero
// TranscodeOptions defaults are used, then mutate may adjust them.
func tcNewRig(t *testing.T, storage vod.Storage, segMS uint64, mutate func(*vod.TranscodeOptions)) *tcRig {
	t.Helper()
	ffmpeg := tcFFmpeg(t)
	log := &tcEventLog{}
	opts := vod.Options{
		Root:              tcCorpus(t),
		SegmentDurationMS: segMS,
		Logger:            slog.New(slog.NewTextHandler(io.Discard, nil)),
		Hooks:             vod.Hooks{OnTranscode: log.hook},
		Transcode: vod.TranscodeOptions{
			FFmpegPath:     ffmpeg,
			Storage:        storage,
			CacheBytes:     1 << 30,
			SegmentTimeout: 60 * time.Second,
		},
	}
	if storage == vod.StorageDisk {
		opts.Transcode.WorkDir = t.TempDir()
	}
	if mutate != nil {
		mutate(&opts.Transcode)
	}
	hwBackend := os.Getenv("VOD_HW")
	if hwBackend != "" {
		opts.Transcode.HWAccel = hwBackend
		// VOD_HW_DECODE=on runs the same gate in full mode (decode and scale on
		// the device).
		opts.Transcode.HWDecode = os.Getenv("VOD_HW_DECODE")
	}
	e, err := vod.New(opts)
	if err != nil {
		t.Fatalf("vod.New: %v", err)
	}
	if hwBackend != "" {
		tcWaitHW(t, e, hwBackend)
	}
	srv := httptest.NewServer(e.Handler())
	r := &tcRig{t: t, srv: srv, client: srv.Client(), engine: e, log: log}
	t.Cleanup(func() { r.Close(t) })
	return r
}

// tcSegmentCount reads the media playlist of the engine's grid and returns the
// number of segments it advertises. The playlist is built from the same grid
// the session manager uses (D3), so this is the authoritative N.
func tcSegmentCount(t *testing.T, r *tcRig, id, token string) int {
	t.Helper()
	body := string(r.mustFetch(t, tcIndexURL(id, token)))
	n := 0
	for _, line := range strings.Split(body, "\n") {
		line = strings.TrimSpace(line)
		if line != "" && !strings.HasPrefix(line, "#") {
			n++
		}
	}
	if n == 0 {
		t.Fatalf("media playlist lists no segments:\n%s", body)
	}
	return n
}

// tcWriteSegment writes a downloaded segment to a temp file for ffmpeg/ffprobe.
func tcWriteSegment(t *testing.T, name string, body []byte) string {
	t.Helper()
	path := filepath.Join(t.TempDir(), name)
	if err := os.WriteFile(path, body, 0o600); err != nil {
		t.Fatalf("write %s: %v", name, err)
	}
	return path
}

// tcPackets is ffprobe's packet table for one stream.
type tcPackets struct {
	Packets []struct {
		PTSTime string `json:"pts_time"`
		Flags   string `json:"flags"`
	} `json:"packets"`
}

func tcProbePackets(t *testing.T, ffprobe, path, stream string) tcPackets {
	t.Helper()
	out := tcRun(t, ffprobe, "-v", "error", "-select_streams", stream,
		"-show_entries", "packet=pts_time,flags", "-of", "json", path)
	var p tcPackets
	if err := json.Unmarshal(out, &p); err != nil {
		t.Fatalf("ffprobe packets JSON: %v: %s", err, out)
	}
	return p
}

// tcFirstPTS returns the first packet's PTS of a stream.
func tcFirstPTS(t *testing.T, ffprobe, path, stream string) float64 {
	t.Helper()
	p := tcProbePackets(t, ffprobe, path, stream)
	for _, pkt := range p.Packets {
		if pkt.PTSTime == "" {
			continue
		}
		v, err := strconv.ParseFloat(pkt.PTSTime, 64)
		if err != nil {
			t.Fatalf("parse pts_time %q: %v", pkt.PTSTime, err)
		}
		return v
	}
	t.Fatalf("stream %s has no packets in %s", stream, filepath.Base(path))
	return 0
}

// tcSegmentFrame decodes frame n of a segment as the Y plane (gray) at the
// output geometry. Selecting by frame number avoids every seek-time ambiguity
// in an MPEG-TS file whose first PTS is 10 s + k*D.
func tcSegmentFrame(t *testing.T, ffmpeg, path string, n, width, height int) []byte {
	t.Helper()
	filter := fmt.Sprintf(`select=eq(n\,%d)`, n)
	frame := tcRun(t, ffmpeg, "-hide_banner", "-loglevel", "error", "-i", path,
		"-vf", filter, "-frames:v", "1", "-pix_fmt", "gray", "-f", "rawvideo", "-")
	if len(frame) != width*height {
		t.Fatalf("decoded frame %d of %s has %d luma bytes, want %d (is the output %dx%d?)",
			n, filepath.Base(path), len(frame), width*height, width, height)
	}
	return frame
}

// tcSourceFrame decodes one source frame as gray, applying the same filter
// chain the encoder uses (overlay for burn-in, then scale, then yuv420p).
func tcSourceFrame(t *testing.T, ffmpeg, src, ss, filterGraph string, width, height int) []byte {
	t.Helper()
	frame := tcRun(t, ffmpeg, "-hide_banner", "-loglevel", "error",
		"-ss", ss, "-i", src, "-filter_complex", filterGraph,
		"-frames:v", "1", "-pix_fmt", "gray", "-f", "rawvideo", "-")
	if len(frame) != width*height {
		t.Fatalf("reference frame at %ss has %d luma bytes, want %d (%dx%d)",
			ss, len(frame), width*height, width, height)
	}
	return frame
}

// tcPSNR returns the whole-frame PSNR of two gray frames and, when rect is
// non-nil, the PSNR over that rectangle.
func tcPSNR(a, b []byte, width int, rect *[4]int) (whole, region float64) {
	whole = tcMSEToPSNR(a, b)
	if rect == nil {
		return whole, math.Inf(1)
	}
	var sum float64
	var n int
	for y := rect[1]; y < rect[3]; y++ {
		for x := rect[0]; x < rect[2]; x++ {
			d := float64(a[y*width+x]) - float64(b[y*width+x])
			sum += d * d
			n++
		}
	}
	if n == 0 || sum == 0 {
		return whole, math.Inf(1)
	}
	return whole, 10 * math.Log10(255*255/(sum/float64(n)))
}

func tcMSEToPSNR(a, b []byte) float64 {
	var sum float64
	for i := range a {
		d := float64(a[i]) - float64(b[i])
		sum += d * d
	}
	if sum == 0 {
		return math.Inf(1)
	}
	return 10 * math.Log10(255*255/(sum/float64(len(a))))
}

// tcOutputSize mirrors the encoder's geometry (plan §6): H is the cap or the
// source height, and the width is what `scale=-2` derives.
func tcOutputSize(srcW, srcH, maxH int) (w, h int) {
	h = srcH
	if maxH > 0 && maxH < h {
		h = maxH
	}
	w = 2 * int(math.Round(float64(srcW*h)/float64(srcH)/2))
	return w, h
}

// tcSecs formats milliseconds as ffmpeg seconds with three decimals.
func tcSecs(ms int) string {
	return fmt.Sprintf("%d.%03d", ms/1000, ms%1000)
}

// tcWait polls cond until it is true or the timeout expires.
func tcWait(timeout time.Duration, cond func() bool) bool {
	deadline := time.Now().Add(timeout)
	for {
		if cond() {
			return true
		}
		if time.Now().After(deadline) {
			return false
		}
		time.Sleep(25 * time.Millisecond)
	}
}

// tcFFmpegChildren lists this process's ffmpeg children. The session manager
// starts every run with exec, so the encoder is a direct child of the test
// binary; tests in this package do not overlap.
func tcFFmpegChildren(t *testing.T) map[int]bool {
	t.Helper()
	out := tcRun(t, "ps", "-axo", "pid=,ppid=,comm=")
	self := os.Getpid()
	pids := map[int]bool{}
	for _, line := range strings.Split(string(out), "\n") {
		fields := strings.Fields(line)
		if len(fields) < 3 {
			continue
		}
		ppid, err := strconv.Atoi(fields[1])
		if err != nil || ppid != self {
			continue
		}
		if strings.Contains(filepath.Base(fields[2]), "ffmpeg") {
			pid, err := strconv.Atoi(fields[0])
			if err != nil {
				continue
			}
			pids[pid] = true
		}
	}
	return pids
}

// tcProcessGone reports that pid no longer exists (ps -p prints nothing).
func tcProcessGone(pid int) bool {
	out, err := exec.Command("ps", "-p", strconv.Itoa(pid), "-o", "pid=").Output()
	if err != nil {
		return true
	}
	return strings.TrimSpace(string(out)) == ""
}

// TestTranscodeTG2BurnInPSNR is the burn-in gate: a segment containing a PGS
// caption must match, frame by frame, the source with the same overlay and the
// same downscale. The whole-frame PSNR catches a wrong picture; the bbox PSNR
// catches a missing caption even though most of the frame still matches.
func TestTranscodeTG2BurnInPSNR(t *testing.T) {
	ffmpeg := tcFFmpeg(t)
	corpus := tcCorpus(t)
	rig := tcNewRig(t, vod.StorageMemory, 0, nil) // 4 s grid

	token := tcToken(tcPGSMaxHeight, true)
	body := rig.mustFetch(t, tcSegURL(tcPGSFixture, 0, token))
	seg := tcWriteSegment(t, "seg-1.ts", body)

	outW, outH := tcOutputSize(1920, 1080, tcPGSMaxHeight)
	if outW != 1280 || outH != 720 {
		t.Fatalf("output size = %dx%d, want 1280x720", outW, outH)
	}

	// The 3.5 s probe point sits at frame 87.5 of a 25 fps timeline; ffmpeg's
	// -ss 3.5 reference emits the first frame at or after 3.5 s, which is 88.
	frameIndex := int(math.Ceil(3.5 * tcPGSFPS))
	enc := tcSegmentFrame(t, ffmpeg, seg, frameIndex, outW, outH)

	// The reference applies the same graph as ffargs: overlay, then the
	// bicubic scale to the output height, then yuv420p.
	refGraph := "[0:v][0:s:0]overlay=eof_action=pass,scale=w=-2:h=" +
		strconv.Itoa(tcPGSMaxHeight) + ":flags=bicubic,format=yuv420p"
	ref := tcSourceFrame(t, ffmpeg, filepath.Join(corpus, tcPGSFixture), "3.5", refGraph, outW, outH)

	// The bbox is scaled by outH/srcH. Round the edges outward so the region
	// contains the whole scaled caption.
	sy := float64(outH) / 1080
	rect := [4]int{
		int(math.Floor(float64(tcPGSBoxX) * sy)),
		int(math.Floor(float64(tcPGSBoxY) * sy)),
		int(math.Ceil(float64(tcPGSBoxX+tcPGSBoxW) * sy)),
		int(math.Ceil(float64(tcPGSBoxY+tcPGSBoxH) * sy)),
	}
	if rect[2] > outW {
		rect[2] = outW
	}
	if rect[3] > outH {
		rect[3] = outH
	}

	whole, region := tcPSNR(enc, ref, outW, &rect)
	t.Logf("burn-in PSNR: whole %.2f dB, bbox %dx%d at (%d,%d) %.2f dB",
		whole, rect[2]-rect[0], rect[3]-rect[1], rect[0], rect[1], region)
	if whole < 30 {
		t.Errorf("whole-frame PSNR = %.2f dB, want >= 30 dB", whole)
	}
	if region < 25 {
		t.Errorf("subtitle-bbox PSNR = %.2f dB, want >= 25 dB (caption missing?)", region)
	}
}

// TestTranscodeTG3Seek is the seek gate: for K in {0, 3, N-1} a cold request
// must produce a segment whose first video frame is the source frame at K*D
// with exactly one keyframe, at the start, and whose first PTS is 10 + K*D. The
// splice check then compares one segment produced by a run started at 0 with
// the same segment produced by a run started at K.
func TestTranscodeTG3Seek(t *testing.T) {
	ffmpeg := tcFFmpeg(t)
	ffprobe := tcFFprobe(t)
	token := tcToken(tcAVMaxHeight, false)

	for _, storage := range []vod.Storage{vod.StorageDisk, vod.StorageMemory} {
		storage := storage
		t.Run(string(storage), func(t *testing.T) {
			grid := tcNewRig(t, storage, tcAVGridMS, nil)
			n := tcSegmentCount(t, grid, tcAVFixture, token)
			if n < 5 {
				t.Fatalf("grid N = %d, want at least 5 for the gate's K values", n)
			}
			grid.Close(t)

			for _, k := range []int{0, 3, n - 1} {
				k := k
				t.Run(fmt.Sprintf("K=%d", k), func(t *testing.T) {
					// A fresh engine per K: "cold, a fresh run at K".
					rig := tcNewRig(t, storage, tcAVGridMS, nil)
					tcCheckSeek(t, rig, ffmpeg, ffprobe, k, token)
				})
			}

			// Segment k+1 exists for k < N-1, so the splice check covers the
			// two K values that have a successor (0 and 3 for N=12).
			for _, k := range []int{0, 3} {
				k := k
				t.Run(fmt.Sprintf("splice K=%d", k), func(t *testing.T) {
					tcCheckSplice(t, storage, ffprobe, k, token)
				})
			}
		})
	}
}

// tcCheckSeek requests segment k first on a cold engine and checks PTS,
// keyframes and the decoded picture.
func tcCheckSeek(t *testing.T, rig *tcRig, ffmpeg, ffprobe string, k int, token string) {
	t.Helper()
	body := rig.mustFetch(t, tcSegURL(tcAVFixture, k, token))
	seg := tcWriteSegment(t, "seg.ts", body)

	wantPTS := float64(tcBaseOffsetMS)/1000 + float64(k*tcAVGridMS)/1000
	if got := tcFirstPTS(t, ffprobe, seg, "v:0"); math.Abs(got-wantPTS) > 0.001 {
		t.Errorf("first video PTS = %.6f, want %.3f (+/- 1 ms)", got, wantPTS)
	}

	packets := tcProbePackets(t, ffprobe, seg, "v:0")
	keyframes := 0
	for i, pkt := range packets.Packets {
		if !strings.Contains(pkt.Flags, "K") {
			continue
		}
		keyframes++
		if i != 0 {
			t.Errorf("keyframe at packet %d, want the first packet to be the only one", i)
		}
	}
	if keyframes != 1 {
		t.Errorf("segment K=%d has %d keyframes, want exactly 1", k, keyframes)
	}

	outW, outH := tcOutputSize(tcAVWidth, tcAVHeight, tcAVMaxHeight)
	enc := tcSegmentFrame(t, ffmpeg, seg, 0, outW, outH)
	refGraph := "scale=w=-2:h=" + strconv.Itoa(tcAVMaxHeight) + ":flags=bicubic,format=yuv420p"
	ref := tcSourceFrame(t, ffmpeg, filepath.Join(tcCorpus(t), tcAVFixture),
		tcSecs(k*tcAVGridMS), refGraph, outW, outH)
	if psnr := tcMSEToPSNR(enc, ref); psnr < 35 {
		t.Errorf("first-frame PSNR at K=%d = %.2f dB, want >= 35 dB", k, psnr)
	} else {
		t.Logf("first-frame PSNR at K=%d = %.2f dB", k, psnr)
	}
}

// tcCheckSplice compares segment k+1 from a run started at 0 (sequentially
// fetched) with segment k+1 from a run started at k.
func tcCheckSplice(t *testing.T, storage vod.Storage, ffprobe string, k int, token string) {
	t.Helper()
	fromZero := tcNewRig(t, storage, tcAVGridMS, nil)
	for j := 0; j <= k; j++ {
		fromZero.mustFetch(t, tcSegURL(tcAVFixture, j, token))
	}
	a := tcWriteSegment(t, "from-zero.ts", fromZero.mustFetch(t, tcSegURL(tcAVFixture, k+1, token)))
	fromZero.Close(t)

	fromK := tcNewRig(t, storage, tcAVGridMS, nil)
	fromK.mustFetch(t, tcSegURL(tcAVFixture, k, token))
	b := tcWriteSegment(t, "from-k.ts", fromK.mustFetch(t, tcSegURL(tcAVFixture, k+1, token)))
	fromK.Close(t)

	aVideo, bVideo := tcFirstPTS(t, ffprobe, a, "v:0"), tcFirstPTS(t, ffprobe, b, "v:0")
	if d := math.Abs(aVideo - bVideo); d > 0.001 {
		t.Errorf("spliced video PTS differ by %.6f s (run from 0: %.6f, run from %d: %.6f), want <= 1 ms",
			d, aVideo, k, bVideo)
	}
	aAudio, bAudio := tcFirstPTS(t, ffprobe, a, "a:0"), tcFirstPTS(t, ffprobe, b, "a:0")
	if d := math.Abs(aAudio - bAudio); d > 0.050 {
		t.Errorf("spliced audio PTS differ by %.6f s (run from 0: %.6f, run from %d: %.6f), want <= 50 ms",
			d, aAudio, k, bAudio)
	}
	t.Logf("splice K=%d: video %.6f vs %.6f, audio %.6f vs %.6f", k, aVideo, bVideo, aAudio, bAudio)
}

// TestTranscodeTG4IdleTeardown fetches two segments, stops, and waits for the
// idle reaper. Within IdleTimeout + ReapInterval + 1 s an end event with reason
// "idle" must fire and the ffmpeg child captured while the run was alive must
// be gone.
func TestTranscodeTG4IdleTeardown(t *testing.T) {
	tcFFmpeg(t)
	token := tcToken(tcAVMaxHeight, false)
	rig := tcNewRig(t, vod.StorageMemory, tcAVGridMS, func(o *vod.TranscodeOptions) {
		o.IdleTimeout = 2 * time.Second
		o.MaxAhead = 2
	})

	before := tcFFmpegChildren(t)
	rig.mustFetch(t, tcSegURL(tcAVFixture, 0, token))
	rig.mustFetch(t, tcSegURL(tcAVFixture, 1, token))
	live := tcFFmpegChildren(t)
	var pids []int
	for pid := range live {
		if !before[pid] {
			pids = append(pids, pid)
		}
	}
	if len(pids) == 0 {
		t.Fatalf("no ffmpeg child while the run is alive; cannot check the teardown (before=%v live=%v)",
			before, live)
	}

	// plan §9: IdleTimeout (2 s) + ReapInterval (5 s) + 1 s.
	bound := 2*time.Second + 5*time.Second + time.Second
	// A hardware run is stopped at MaxAhead instead of paused (backlog B8), so
	// it ends as "ahead" before the idle reaper sees it; either way the run
	// must end and leave no ffmpeg child, which is checked below.
	if !tcWait(bound, func() bool {
		return rig.log.countKind("end", "idle") > 0 || (os.Getenv("VOD_HW") != "" && rig.log.countKind("end", "ahead") > 0)
	}) {
		t.Fatalf("no end event with reason idle within %v: %+v", bound, rig.log.snapshot())
	}
	for _, ev := range rig.log.snapshot() {
		if ev.Kind == "end" && ev.Reason == "idle" {
			t.Logf("idle end: run %d after %v, %d segments", ev.RunID, ev.Duration, ev.Segments)
		}
	}

	if !tcWait(time.Second, func() bool {
		for _, pid := range pids {
			if !tcProcessGone(pid) {
				return false
			}
		}
		return true
	}) {
		for _, pid := range pids {
			if !tcProcessGone(pid) {
				t.Errorf("ffmpeg child %d is still running after the idle end event", pid)
			}
		}
	}
}

// TestTranscodeTG5SharedViewersAndSeeks covers the three TG5 clients.
func TestTranscodeTG5SharedViewersAndSeeks(t *testing.T) {
	tcFFmpeg(t)
	token := tcToken(tcAVMaxHeight, false)

	for _, storage := range []vod.Storage{vod.StorageDisk, vod.StorageMemory} {
		storage := storage
		t.Run(string(storage), func(t *testing.T) {
			t.Run("same position", func(t *testing.T) {
				tcCheckSharedPosition(t, storage, token)
			})
			t.Run("far apart", func(t *testing.T) {
				tcCheckFarApart(t, storage, token)
			})
			t.Run("scrub", func(t *testing.T) {
				tcCheckScrub(t, storage, token)
			})
		})
	}
}

// tcFetchSequence requests every wire segment from first to last in order and
// returns the bodies and statuses. It runs in its own goroutine, so one test
// can play two clients at once; a transport error is recorded as status 0 and
// reported with Errorf (Fatal must not run off the test goroutine).
func tcFetchSequence(t *testing.T, r *tcRig, first, last int, token string) ([][]byte, []int) {
	t.Helper()
	bodies := make([][]byte, 0, last-first+1)
	codes := make([]int, 0, last-first+1)
	for k := first; k <= last; k++ {
		code, body, err := r.tryFetch(context.Background(), tcSegURL(tcAVFixture, k, token))
		if err != nil {
			t.Errorf("GET segment %d: %v", k+1, err)
			code = 0
		}
		codes = append(codes, code)
		bodies = append(bodies, body)
	}
	return bodies, codes
}

// tcCheckSharedPosition is TG5(a): two viewers at the same position share one
// run and both receive every segment byte for byte.
func tcCheckSharedPosition(t *testing.T, storage vod.Storage, token string) {
	t.Helper()
	rig := tcNewRig(t, storage, tcAVGridMS, func(o *vod.TranscodeOptions) {
		o.MaxAhead = 2
	})
	n := tcSegmentCount(t, rig, tcAVFixture, token)

	type result struct {
		bodies [][]byte
		codes  []int
	}
	results := make([]result, 2)
	start := make(chan struct{})
	var wg sync.WaitGroup
	for i := range results {
		i := i
		wg.Add(1)
		go func() {
			defer wg.Done()
			<-start
			results[i].bodies, results[i].codes = tcFetchSequence(t, rig, 0, n-1, token)
		}()
	}
	close(start)
	wg.Wait()

	starts, _ := rig.log.counts()
	if len(starts) != 1 {
		t.Fatalf("two clients at the same position started %d runs, want exactly 1: %+v",
			len(starts), rig.log.snapshot())
	}
	for i, res := range results {
		if len(res.codes) != n {
			t.Fatalf("client %d fetched %d segments, want %d", i, len(res.codes), n)
		}
		for k, code := range res.codes {
			if code != http.StatusOK {
				t.Errorf("client %d segment %d = %d, want 200", i, k+1, code)
			}
		}
	}
	// Both viewers must get the same bytes: the cache serves one copy.
	for k := range results[0].bodies {
		if !bytes.Equal(results[0].bodies[k], results[1].bodies[k]) {
			t.Errorf("segment %d differs between the two viewers", k+1)
		}
	}
}

// tcCheckFarApart is TG5(b): viewers at segment 1 and segment N/2 get two runs,
// every request succeeds, and neither run ends while its client requests.
func tcCheckFarApart(t *testing.T, storage vod.Storage, token string) {
	t.Helper()
	rig := tcNewRig(t, storage, tcAVGridMS, func(o *vod.TranscodeOptions) {
		o.MaxAhead = 2
	})
	n := tcSegmentCount(t, rig, tcAVFixture, token)
	half := n / 2
	if half+3 > n {
		t.Fatalf("grid N = %d is too short for two 3-segment windows", n)
	}

	codes := make([][]int, 2)
	start := make(chan struct{})
	var wg sync.WaitGroup

	// Each viewer reads a normal readahead window (3 segments), not the whole
	// file: at 240p this encoder produces a segment every ~25 ms, so a viewer
	// that played to the end would see its run finish at EOF before the last
	// request, which the gate's "neither ends while requesting" rules out.
	// Client 0 starts at segment 1; client 1 at segment N/2.
	ranges := [][2]int{{0, 2}, {half, half + 2}}
	for i := range codes {
		i := i
		wg.Add(1)
		go func() {
			defer wg.Done()
			<-start
			_, codes[i] = tcFetchSequence(t, rig, ranges[i][0], ranges[i][1], token)
		}()
	}
	close(start)
	wg.Wait()

	for i, client := range codes {
		for j, code := range client {
			if code != http.StatusOK {
				t.Errorf("client %d segment %d = %d, want 200", i, ranges[i][0]+j+1, code)
			}
		}
	}

	starts, ends := rig.log.counts()
	if len(starts) != 2 {
		t.Errorf("two distant viewers started %d runs, want 2: %+v", len(starts), rig.log.snapshot())
	}
	if len(ends) != 0 {
		t.Errorf("%d run(s) ended while a client was still requesting: %+v", len(ends), rig.log.snapshot())
	}
	startSegments := map[int]bool{}
	for _, ev := range rig.log.snapshot() {
		if ev.Kind == "start" {
			startSegments[ev.StartSegment] = true
		}
	}
	if !startSegments[1] || !startSegments[half+1] {
		t.Errorf("run start segments = %v, want 1 and %d", startSegments, half+1)
	}
}

// tcCheckScrub is TG5(c): random cancelled seeks must not leak runs or produce
// 502s, and the three segments fetched afterwards must succeed.
func tcCheckScrub(t *testing.T, storage vod.Storage, token string) {
	t.Helper()
	rig := tcNewRig(t, storage, tcAVGridMS, func(o *vod.TranscodeOptions) {
		o.MaxAhead = 2
		o.IdleTimeout = 2 * time.Second
	})
	n := tcSegmentCount(t, rig, tcAVFixture, token)

	rng := rand.New(rand.NewSource(20261023))
	badGateway := 0
	for i := 0; i < 20; i++ {
		k := rng.Intn(n)
		ctx, cancel := context.WithTimeout(context.Background(), 200*time.Millisecond)
		code, _, err := rig.tryFetch(ctx, tcSegURL(tcAVFixture, k, token))
		cancel()
		// A cancelled request is the normal case; a segment that was already
		// cached comes back with a status.
		if err == nil && code == http.StatusBadGateway {
			badGateway++
		}
	}
	if badGateway > 0 {
		t.Errorf("%d cancelled seek(s) answered 502, want none", badGateway)
	}

	for k := 0; k < 3; k++ {
		code, body := rig.fetch(tcSegURL(tcAVFixture, k, token))
		if code != http.StatusOK {
			t.Fatalf("in-order segment %d after the scrub = %d: %s", k+1, code, body)
		}
	}

	// Abandoned runs are stopped asynchronously; the idle reaper covers runs
	// that served a segment. Wait out both bounds before counting.
	bound := 2*time.Second + 5*time.Second + time.Second
	if !tcWait(bound, func() bool { return rig.log.live() <= 1 }) {
		t.Errorf("live runs at the end = %d, want at most 1: %+v", rig.log.live(), rig.log.snapshot())
	}

	rig.Close(t)
	starts, ends := rig.log.counts()
	if len(starts) == 0 {
		t.Fatal("the scrub started no run")
	}
	for id, count := range starts {
		if count != 1 || ends[id] != 1 {
			t.Errorf("run %d: %d start(s), %d end(s); want 1 and 1", id, count, ends[id])
		}
	}
}

// TestTranscodeTG6LongPause is the long-pause gate (about 2.5 min). It is
// behind VOD_TRANSCODE_LONG so `go test ./...` stays fast; make
// check-transcode sets it. No hook in the public API reports "paused", so the
// test waits a fixed, conservative 10 s after segment 1 for the throttle to
// take effect.
func TestTranscodeTG6LongPause(t *testing.T) {
	if os.Getenv("VOD_TRANSCODE_LONG") != "1" {
		t.Skip("long gate: set VOD_TRANSCODE_LONG=1 (make -C tests check-transcode)")
	}
	tcFFmpeg(t)
	token := tcToken(tcAVMaxHeight, false)
	rig := tcNewRig(t, vod.StorageMemory, tcAVGridMS, func(o *vod.TranscodeOptions) {
		o.MaxAhead = 2
		// The 120 s wait is longer than the 60 s default idle teardown; the
		// gate expects the paused run to survive, so the idle bound is raised.
		o.IdleTimeout = 10 * time.Minute
		o.SegmentTimeout = 60 * time.Second
	})

	rig.mustFetch(t, tcSegURL(tcAVFixture, 0, token))
	time.Sleep(10 * time.Second)  // conservative wait for the MaxAhead pause
	time.Sleep(120 * time.Second) // §9's pause window

	for k := 1; k <= 5; k++ {
		body := rig.mustFetch(t, tcSegURL(tcAVFixture, k, token))
		if len(body) == 0 {
			t.Fatalf("segment %d is empty after the pause", k+1)
		}
	}

	if os.Getenv("VOD_HW") != "" {
		// A hardware run is stopped at MaxAhead instead of paused (a hardware
		// encoder session does not survive a long SIGSTOP), so the segments
		// above were served by restarted runs. Only the end reasons are checked.
		rig.Close(t)
		for _, ev := range rig.log.snapshot() {
			if ev.Kind == "end" && ev.Reason != "closed" && ev.Reason != "ahead" && ev.Reason != "finished" {
				t.Errorf("end with reason %q; want ahead, finished or closed", ev.Reason)
			}
		}
		return
	}
	starts, ends := rig.log.counts()
	if len(starts) != 1 {
		t.Errorf("runs started across the pause = %d, want 1 (the same run resumed): %+v",
			len(starts), rig.log.snapshot())
	}
	if len(ends) != 0 {
		t.Errorf("%d run(s) ended before Close: %+v", len(ends), rig.log.snapshot())
	}

	rig.Close(t)
	starts, ends = rig.log.counts()
	for id, count := range starts {
		if count != 1 || ends[id] != 1 {
			t.Errorf("run %d: %d start(s), %d end(s); want 1 and 1", id, count, ends[id])
		}
	}
	for _, ev := range rig.log.snapshot() {
		if ev.Kind == "end" && ev.Reason != "closed" {
			t.Errorf("end with reason %q after the paused run; want closed", ev.Reason)
		}
	}
}

// tcWaitHW waits for the background hardware probe and fails unless the backend
// became the active encoder (backlog B8, HG3): `make check-transcode-hw` forces
// a backend through VOD_HW, and a missing one must fail, not fall back to
// software and pass.
func tcWaitHW(t *testing.T, e *vod.Engine, backend string) {
	t.Helper()
	deadline := time.Now().Add(2 * time.Minute)
	for time.Now().Before(deadline) {
		tc := e.Capabilities().Transcode
		if tc != nil && len(tc.HWBackends) > 0 {
			if tc.HWAccel != backend {
				t.Fatalf("hardware backend %q not active (active %q): %+v", backend, tc.HWAccel, tc.HWBackends)
			}
			return
		}
		time.Sleep(50 * time.Millisecond)
	}
	t.Fatalf("hardware probe for %q did not finish", backend)
}
