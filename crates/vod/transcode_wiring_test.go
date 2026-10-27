package vod

// Wiring tests for B6: the engine's transcode availability, the public event
// mapping, the Close order, and a real end-to-end stream through the handler.
// The tests that run ffmpeg skip when it is not installed; every other
// assertion still runs.

import (
	"context"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/vod/internal/transcode/ffargs"
	"github.com/kownip/vod/internal/transcode/session"
	"github.com/kownip/vod/internal/transcode/spec"
)

// transcodeWiringLogger keeps the store's startup line and the session logs out
// of the test output; neither is an assertion here.
func transcodeWiringLogger() *slog.Logger {
	return slog.New(slog.NewTextHandler(io.Discard, nil))
}

// transcodeWiringTarget is the master the acceptance run curls: 480p, 1 Mbps,
// video 1 and audio 1 explicitly selected (D13).
func transcodeWiringTarget() Target {
	return Target{
		Protocol: ProtocolHLS, Packager: PackagerMPEGTS,
		Video: 1, Audio: 1, OnlySelected: true,
		Transcode: &TranscodeSpec{VideoCodec: "h264", MaxHeight: 480, MaxBitrateBPS: 1_000_000},
	}
}

// TestNewTranscodeAvailabilityMatrix pins the two states of an engine. Without
// Options.Transcode.FFmpegPath nothing changes: no ffmpeg is run, the matrix
// stays remux-only, CanServe refuses every transcode track as
// transcode_unavailable, and a -q URL is a 404. With it, the section and the
// rows appear and the same URL is served.
func TestNewTranscodeAvailabilityMatrix(t *testing.T) {
	dir := probeCorpusDir(t)
	const master = "/hls/avc_aac.mp4/master-v1-a1-qh480r1000.m3u8"

	off, err := New(Options{Root: dir, Logger: transcodeWiringLogger()})
	if err != nil {
		t.Fatalf("New (disabled): %v", err)
	}
	defer off.Close()

	if off.transcodeOn || off.transcode != nil {
		t.Errorf("transcoding is on without FFmpegPath: on=%v manager=%v", off.transcodeOn, off.transcode != nil)
	}
	if caps := off.Capabilities(); caps.Transcode != nil {
		t.Errorf("Capabilities().Transcode = %+v, want nil", caps.Transcode)
	} else if got, want := len(caps.Entries), len(CapabilityMatrix().Entries); got != want {
		t.Errorf("entries = %d, want the %d remux rows", got, want)
	}

	info, err := off.Probe(context.Background(), "avc_aac.mp4")
	if err != nil {
		t.Fatalf("Probe: %v", err)
	}
	verdict, err := off.CanServe(info, transcodeWiringTarget())
	if err != nil {
		t.Fatalf("CanServe (disabled): %v", err)
	}
	if verdict.OK {
		t.Error("CanServe (disabled) returned OK")
	}
	if len(verdict.Tracks) == 0 {
		t.Fatal("CanServe (disabled) returned no track verdicts")
	}
	for i, tv := range verdict.Tracks {
		if tv.Served || tv.Reason != ReasonTranscodeUnavailable {
			t.Errorf("track %d = %+v, want refused as %q", i, tv, ReasonTranscodeUnavailable)
		}
	}

	offSrv := httptest.NewServer(off.Handler())
	defer offSrv.Close()
	if code, body := transcodeWiringStatus(t, offSrv.URL+master); code != http.StatusNotFound {
		t.Errorf("GET %s with transcoding off = %d, want 404: %s", master, code, body)
	}

	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not installed")
	}
	on, err := New(Options{
		Root:   dir,
		Logger: transcodeWiringLogger(),
		Transcode: TranscodeOptions{
			FFmpegPath: ffmpeg,
			Storage:    StorageMemory,
			CacheBytes: 64 << 20,
		},
	})
	if err != nil {
		t.Fatalf("New (enabled): %v", err)
	}
	defer on.Close()

	if !on.transcodeOn || on.transcode == nil || on.segments == nil || on.loopServer == nil {
		t.Fatalf("enabled engine is incomplete: %+v", on)
	}
	caps := on.Capabilities()
	if caps.Transcode == nil {
		t.Fatal("Capabilities().Transcode = nil, want the section")
	}
	if got, want := caps.Transcode.VideoCodecs, []string{"h264"}; !reflect.DeepEqual(got, want) {
		t.Errorf("VideoCodecs = %v, want %v", got, want)
	}
	if got, want := caps.Transcode.AudioCodecs, []string{"aac"}; !reflect.DeepEqual(got, want) {
		t.Errorf("AudioCodecs = %v, want %v", got, want)
	}
	if got, want := caps.Transcode.BurnIn, []string{"pgs", "vobsub"}; !reflect.DeepEqual(got, want) {
		t.Errorf("BurnIn = %v, want %v", got, want)
	}
	if caps.Transcode.HDR || caps.Transcode.HWAccel != "" || caps.Transcode.MaxHeight != 2160 {
		t.Errorf("transcode section = %+v, want software, SDR, 2160", caps.Transcode)
	}
	if !strings.Contains(caps.Transcode.FFmpeg, "ffmpeg version") {
		t.Errorf("FFmpeg = %q, want the version line", caps.Transcode.FFmpeg)
	}
	var gotVideo, gotAudio bool
	rows := map[Target]map[string]bool{}
	for _, entry := range caps.Entries {
		if entry.Mode != ModeTranscode {
			continue
		}
		if entry.Target.Protocol != ProtocolHLS {
			t.Errorf("transcode row on %s+%s", entry.Target.Protocol, entry.Target.Packager)
		}
		if rows[entry.Target] == nil {
			rows[entry.Target] = map[string]bool{}
		}
		rows[entry.Target][entry.Codec] = true
		switch entry.Codec {
		case "h264":
			gotVideo = true
		case "aac":
			gotAudio = true
		}
	}
	if !gotVideo || !gotAudio {
		t.Errorf("transcode rows: h264=%v aac=%v, want both", gotVideo, gotAudio)
	}
	// Both HLS packagers are advertised: the same encoder output in MPEG-TS or
	// fMP4 (B6c). DASH has no transcode rows.
	wantTargets := []Target{
		{Protocol: ProtocolHLS, Packager: PackagerMPEGTS},
		{Protocol: ProtocolHLS, Packager: PackagerFMP4},
	}
	for _, target := range wantTargets {
		for _, codec := range []string{"h264", "aac"} {
			if !rows[target][codec] {
				t.Errorf("no %s transcode row on %s+%s", codec, target.Protocol, target.Packager)
			}
		}
	}
	if len(rows) != len(wantTargets) {
		t.Errorf("transcode rows on %d targets, want %d: %+v", len(rows), len(wantTargets), rows)
	}
	if got := caps.Transcode.Targets; !reflect.DeepEqual(got, wantTargets) {
		t.Errorf("Transcode.Targets = %+v, want %+v", got, wantTargets)
	}

	verdict, err = on.CanServe(info, transcodeWiringTarget())
	if err != nil {
		t.Fatalf("CanServe (enabled): %v", err)
	}
	if !verdict.OK || verdict.Mode != ModeTranscode {
		t.Errorf("CanServe (enabled) = OK %v Mode %q, want true/transcode: %+v", verdict.OK, verdict.Mode, verdict)
	}
	for i, tv := range verdict.Tracks {
		if tv.Served && info.Tracks[i].Type == TrackVideo && (tv.Mode != ModeTranscode) {
			t.Errorf("video track %d served as %q, want transcode", i, tv.Mode)
		}
	}

	onSrv := httptest.NewServer(on.Handler())
	defer onSrv.Close()
	code, body := transcodeWiringStatus(t, onSrv.URL+master)
	if code != http.StatusOK {
		t.Fatalf("GET %s with transcoding on = %d, want 200: %s", master, code, body)
	}
	if !strings.Contains(string(body), "-qh480r1000") {
		t.Errorf("master does not carry the -q token:\n%s", body)
	}

	if err := on.Close(); err != nil {
		t.Errorf("Close: %v", err)
	}
}

// TestTranscodeEventMapping pins the session-to-public conversion field by
// field: the hook must never expose internal types or lose the reason.
func TestTranscodeEventMapping(t *testing.T) {
	inner := session.Event{
		Kind: "end", ID: "item", Stream: "0123456789abcdef", RunID: 7,
		Spec:         spec.Spec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3_000_000, BurnSubtitle: 2},
		StartSegment: 3, Segments: 5, Reason: "idle", Duration: 1500 * time.Millisecond,
		Err: io.EOF, Running: 1,
	}
	want := TranscodeEvent{
		Kind: "end", ID: "item", Stream: "0123456789abcdef", RunID: 7,
		Spec:         TranscodeSpec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3_000_000, BurnSubtitle: 2},
		StartSegment: 3, Segments: 5, Reason: "idle", Duration: 1500 * time.Millisecond,
		Err: io.EOF, Running: 1,
	}
	if got := transcodeEventFromSession(inner); !reflect.DeepEqual(got, want) {
		t.Errorf("mapping:\n got %+v\nwant %+v", got, want)
	}
}

// TestDetectConfirmsTranscodeDecoders is the §12 T5 deviation check: the static
// decodable set (h264, hevc, av1, vp8, vp9) must match the installed ffmpeg's
// decoders, because CanServe advertises it without asking the binary.
func TestDetectConfirmsTranscodeDecoders(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not installed")
	}
	info, err := ffargs.Detect(context.Background(), ffmpeg)
	if err != nil {
		t.Fatalf("Detect: %v", err)
	}
	if err := info.Require(); err != nil {
		t.Fatalf("Require: %v", err)
	}
	if missing := missingTranscodeDecoders(info); len(missing) > 0 {
		t.Errorf("ffmpeg lacks decoders the matrix advertises: %v", missing)
	}
}

// TestTranscodeSubtitleRenditionMap drives the -q WebVTT path through vod.New.
// A converted embedded subtitle's header is only "WEBVTT", so the 900000 tick
// map has to be inserted; the remux rendition of the same track must not carry
// it. No encoder runs for a .vtt request.
func TestTranscodeSubtitleRenditionMap(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not installed")
	}
	dir := probeCorpusDir(t)
	e, err := New(Options{
		Root:      dir,
		Logger:    transcodeWiringLogger(),
		Transcode: TranscodeOptions{FFmpegPath: ffmpeg, Storage: StorageMemory},
	})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	defer e.Close()
	srv := httptest.NewServer(e.Handler())
	defer srv.Close()

	const mapLine = "X-TIMESTAMP-MAP=MPEGTS:900000,LOCAL:00:00:00.000"
	body := transcodeWiringGet(t, srv.URL+"/hls/avc_aac_subs.mkv/seg-1-v1-a1-t1-qh480r1000.vtt")
	if !strings.HasPrefix(string(body), "WEBVTT\n"+mapLine+"\n\n") {
		t.Errorf("transcoded .vtt header:\n%q\nwant WEBVTT followed by %q", body, mapLine)
	}

	remux := transcodeWiringGet(t, srv.URL+"/hls/avc_aac_subs.mkv/seg-1-t1.vtt")
	if strings.Contains(string(remux), "MPEGTS:900000") {
		t.Errorf("remux .vtt carries the transcode map:\n%q", remux)
	}
}

// TestCloseClosesManagerBeforeSegmentCache proves the plan's Close order with a
// real run. The hook fires while the Manager is closing and reads the segment
// cache: a cache that was already closed would report zero bytes. After Close
// no ffmpeg child of the test process may remain, and the work directory must
// hold nothing but the marker.
func TestCloseClosesManagerBeforeSegmentCache(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not installed")
	}
	dir := probeCorpusDir(t)
	work := t.TempDir()

	var (
		mu          sync.Mutex
		events      []TranscodeEvent
		bytesAtEnd  int64 = -1
		closedEnded       = false
	)
	var e *Engine
	e, err = New(Options{
		Root:   dir,
		Logger: transcodeWiringLogger(),
		Transcode: TranscodeOptions{
			FFmpegPath:     ffmpeg,
			Storage:        StorageDisk,
			WorkDir:        work,
			CacheBytes:     1 << 30,
			IdleTimeout:    time.Minute,
			SegmentTimeout: 30 * time.Second,
			MaxAhead:       1, // the run pauses after two segments and stays alive
		},
		Hooks: Hooks{OnTranscode: func(ev TranscodeEvent) {
			mu.Lock()
			defer mu.Unlock()
			events = append(events, ev)
			if ev.Kind == "end" {
				bytesAtEnd = e.segments.Bytes()
				if ev.Reason == "closed" {
					closedEnded = true
				}
			}
		}},
	})
	if err != nil {
		t.Fatalf("New: %v", err)
	}

	srv := httptest.NewServer(e.Handler())
	defer srv.Close()

	resp, err := http.Get(srv.URL + "/hls/avc_aac.mp4/seg-1-v1-a1-qh480r1000.ts")
	if err != nil {
		t.Fatalf("GET segment: %v", err)
	}
	body, err := io.ReadAll(resp.Body)
	resp.Body.Close()
	if err != nil {
		t.Fatalf("read segment: %v", err)
	}
	if resp.StatusCode != http.StatusOK || len(body) == 0 {
		t.Fatalf("GET segment = %d (%d bytes), want 200", resp.StatusCode, len(body))
	}
	if got := e.transcode.Running(); got == 0 {
		t.Fatal("the run ended before Close; the ordering check needs a live one")
	}

	if err := e.Close(); err != nil {
		t.Fatalf("Close: %v", err)
	}

	mu.Lock()
	defer mu.Unlock()
	starts := make(map[uint64]int)
	ends := make(map[uint64]int)
	var last TranscodeEvent
	for _, ev := range events {
		last = ev
		switch ev.Kind {
		case "start":
			starts[ev.RunID]++
		case "end":
			ends[ev.RunID]++
		}
	}
	if len(starts) == 0 {
		t.Fatal("no start event was delivered")
	}
	for id, n := range starts {
		if n != 1 || ends[id] != 1 {
			t.Errorf("run %d: %d starts, %d ends; want 1 and 1", id, n, ends[id])
		}
	}
	if !closedEnded {
		t.Errorf("no end event with reason closed; events: %+v", events)
	}
	if last.Running != 0 {
		t.Errorf("last event Running = %d, want 0", last.Running)
	}
	if bytesAtEnd <= 0 {
		t.Errorf("segment cache held %d bytes when the manager delivered end; the cache was closed first", bytesAtEnd)
	}

	entries, err := os.ReadDir(work)
	if err != nil {
		t.Fatalf("read work dir: %v", err)
	}
	for _, ent := range entries {
		if ent.Name() != ".vod-transcode" {
			t.Errorf("work dir still holds %q after Close", ent.Name())
		}
	}
	assertNoFFmpegChildren(t)
}

// TestTranscodeEndToEnd serves a real transcoded stream through vod.New: the
// master, its media playlist and segment 1, whose bytes must be MPEG-TS and
// whose streams ffprobe must read as H.264 video plus AAC audio.
func TestTranscodeEndToEnd(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not installed")
	}
	ffprobe, err := exec.LookPath("ffprobe")
	if err != nil {
		t.Skip("ffprobe not installed")
	}
	dir := probeCorpusDir(t)

	e, err := New(Options{
		Root:   dir,
		Logger: transcodeWiringLogger(),
		Transcode: TranscodeOptions{
			FFmpegPath:     ffmpeg,
			Storage:        StorageMemory,
			CacheBytes:     256 << 20,
			SegmentTimeout: 60 * time.Second,
		},
	})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	defer e.Close()

	srv := httptest.NewServer(e.Handler())
	defer srv.Close()

	master := transcodeWiringGet(t, srv.URL+"/hls/avc_aac.mp4/master-v1-a1-qh480r1000.m3u8")
	indexURI := transcodeWiringFirstURI(t, master)
	index := transcodeWiringGet(t, srv.URL+"/hls/avc_aac.mp4/"+indexURI)
	segmentURI := transcodeWiringFirstURI(t, index)
	if !strings.HasSuffix(segmentURI, ".ts") {
		t.Fatalf("first media playlist URI %q is not an MPEG-TS segment", segmentURI)
	}
	segment := transcodeWiringGet(t, srv.URL+"/hls/avc_aac.mp4/"+segmentURI)
	if len(segment) == 0 {
		t.Fatal("segment 1 is empty")
	}
	if segment[0] != 0x47 {
		t.Errorf("segment 1 starts with 0x%02x, want the MPEG-TS sync byte 0x47", segment[0])
	}

	path := filepath.Join(t.TempDir(), "seg-1.ts")
	if err := os.WriteFile(path, segment, 0o600); err != nil {
		t.Fatalf("write segment: %v", err)
	}
	out, err := exec.Command(ffprobe, "-v", "error", "-show_entries",
		"stream=codec_type,codec_name", "-of", "csv=p=0", path).Output()
	if err != nil {
		t.Fatalf("ffprobe: %v", err)
	}
	probed := string(out)
	if !strings.Contains(probed, "h264") || !strings.Contains(probed, "aac") {
		t.Errorf("ffprobe on segment 1 = %q, want h264 video and aac audio", probed)
	}
}

// transcodeWiringStatus performs one GET and returns the status and body.
func transcodeWiringStatus(t *testing.T, url string) (int, []byte) {
	t.Helper()
	resp, err := http.Get(url)
	if err != nil {
		t.Fatalf("GET %s: %v", url, err)
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(resp.Body)
	if err != nil {
		t.Fatalf("GET %s: read body: %v", url, err)
	}
	return resp.StatusCode, body
}

// transcodeWiringGet requires a 200 and returns the body.
func transcodeWiringGet(t *testing.T, url string) []byte {
	t.Helper()
	resp, err := http.Get(url)
	if err != nil {
		t.Fatalf("GET %s: %v", url, err)
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(resp.Body)
	if err != nil {
		t.Fatalf("GET %s: read body: %v", url, err)
	}
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("GET %s = %d: %s", url, resp.StatusCode, body)
	}
	return body
}

// transcodeWiringFirstURI returns the first non-comment, non-empty line of a
// playlist: the media playlist in a master, the first segment in an index.
func transcodeWiringFirstURI(t *testing.T, playlist []byte) string {
	t.Helper()
	for _, line := range strings.Split(string(playlist), "\n") {
		line = strings.TrimSpace(line)
		if line == "" || strings.HasPrefix(line, "#") {
			continue
		}
		return line
	}
	t.Fatalf("playlist has no URI:\n%s", playlist)
	return ""
}

// assertNoFFmpegChildren fails when the test process still has an ffmpeg child:
// Close must leave no encoder behind.
func assertNoFFmpegChildren(t *testing.T) {
	t.Helper()
	out, err := exec.Command("ps", "-axo", "pid=,ppid=,comm=").Output()
	if err != nil {
		t.Fatalf("ps: %v", err)
	}
	pid := os.Getpid()
	for _, line := range strings.Split(string(out), "\n") {
		fields := strings.Fields(line)
		if len(fields) < 3 {
			continue
		}
		if fields[1] != strconv.Itoa(pid) {
			continue
		}
		if strings.Contains(filepath.Base(fields[2]), "ffmpeg") {
			t.Errorf("ffmpeg child still running after Close: %s", line)
		}
	}
}
