package vod_test

// B6 MPEG-TS counterpart of the fMP4 "a stopped run stores nothing" fix
// (internal/transcode/session/upload.go, commit 9c5dd7e). ffmpeg treats SIGTERM
// as "finish": it closes the segment it is writing and uploads it, however few
// frames that segment holds. Such a segment is not on the grid, and a later
// viewer must not be served it from the cache.
//
// The test drives a real run until it pauses at MaxAhead, lets the idle reaper
// stop it (SIGTERM), and then checks every segment the server hands out against
// a clean run of the same grid: same packet count, full grid duration, and a
// first PTS on the grid. A partial segment stored by the stopping run shows up
// as a short segment with too few packets on the segment it was writing.

import (
	"encoding/json"
	"fmt"
	"os"
	"strconv"
	"testing"
	"time"

	"github.com/kownip/vod"
)

// tsPacketTimes is the packet table with durations, which tcPackets does not
// carry; the span check needs them.
type tsPacketTimes struct {
	Packets []struct {
		PTSTime      string `json:"pts_time"`
		DurationTime string `json:"duration_time"`
	} `json:"packets"`
}

// tsVideoSpan returns the presentation span [min PTS, max(PTS+duration)] of the
// first video stream in a segment file.
func tsVideoSpan(t *testing.T, ffprobe, path string) (first, end float64) {
	t.Helper()
	out := tcRun(t, ffprobe, "-v", "error", "-select_streams", "v:0",
		"-show_entries", "packet=pts_time,duration_time", "-of", "json", path)
	var p tsPacketTimes
	if err := json.Unmarshal(out, &p); err != nil {
		t.Fatalf("ffprobe packets JSON: %v: %s", err, out)
	}
	if len(p.Packets) == 0 {
		t.Fatalf("segment %s has no video packets", path)
	}
	first, end = 0, 0
	for i, pkt := range p.Packets {
		if pkt.PTSTime == "" {
			continue
		}
		pts, err := strconv.ParseFloat(pkt.PTSTime, 64)
		if err != nil {
			t.Fatalf("parse pts_time %q: %v", pkt.PTSTime, err)
		}
		dur := 0.0
		if pkt.DurationTime != "" {
			if dur, err = strconv.ParseFloat(pkt.DurationTime, 64); err != nil {
				t.Fatalf("parse duration_time %q: %v", pkt.DurationTime, err)
			}
		}
		if i == 0 || pts < first {
			first = pts
		}
		if pts+dur > end {
			end = pts + dur
		}
	}
	return first, end
}

// tsGridSegment measures one served segment: video packet count and span.
type tsGridSegment struct {
	packets int
	first   float64
	dur     float64
}

func tsMeasureSegment(t *testing.T, ffprobe string, body []byte, name string) tsGridSegment {
	t.Helper()
	path := tcWriteSegment(t, name, body)
	pkts := tcProbePackets(t, ffprobe, path, "v:0").Packets
	first, end := tsVideoSpan(t, ffprobe, path)
	return tsGridSegment{packets: len(pkts), first: first, dur: end - first}
}

// TestTranscodeMPEGTSPartialSegmentDiscarded is the end-to-end half of the
// stopping-run gate on the MPEG-TS path.
func TestTranscodeMPEGTSPartialSegmentDiscarded(t *testing.T) {
	if os.Getenv("VOD_HW") != "" {
		t.Skip("a hardware run is stopped at MaxAhead, never paused and reaped idle; the stop path is covered by the session tests")
	}
	tcFFmpeg(t)
	ffprobe := tcFFprobe(t)
	token := tcToken(tcAVMaxHeight, false)
	grid := float64(tcAVGridMS) / 1000

	// A clean run of the same grid: the shape every segment must have.
	ref := tcNewRig(t, vod.StorageMemory, tcAVGridMS, nil)
	n := tcSegmentCount(t, ref, tcAVFixture, token)
	if n < 4 {
		t.Fatalf("grid N = %d, want at least 4 segments", n)
	}
	want := make([]tsGridSegment, n)
	for k := 0; k < n; k++ {
		want[k] = tsMeasureSegment(t, ffprobe,
			ref.mustFetch(t, tcSegURL(tcAVFixture, k, token)),
			fmt.Sprintf("ref-%02d.ts", k+1))
	}
	ref.Close(t)

	// One viewer asks for segment 0 only. ffmpeg gets ahead of the request
	// until MaxAhead 1 pauses it, then the idle reaper stops the run while it
	// is writing the next segment. SIGTERM makes ffmpeg close and upload that
	// segment with the few frames it holds.
	rig := tcNewRig(t, vod.StorageMemory, tcAVGridMS, func(o *vod.TranscodeOptions) {
		o.IdleTimeout = time.Second
		o.MaxAhead = 1
	})
	rig.mustFetch(t, tcSegURL(tcAVFixture, 0, token))

	bound := time.Second + 5*time.Second + time.Second
	if !tcWait(bound, func() bool { return rig.log.countKind("end", "idle") > 0 }) {
		t.Fatalf("no idle end within %v: %+v", bound, rig.log.snapshot())
	}
	for _, ev := range rig.log.snapshot() {
		if ev.Kind == "end" {
			t.Logf("stopped run %d: reason %q after %v, %d segments finished",
				ev.RunID, ev.Reason, ev.Duration, ev.Segments)
			if ev.Segments >= n {
				t.Fatalf("the run finished all %d segments before it was stopped; the source was exhausted", n)
			}
		}
	}

	// Every later segment is served from the cache if the stopping run stored
	// one, otherwise from a run started at the missing index.
	for k := 1; k < n; k++ {
		got := tsMeasureSegment(t, ffprobe,
			rig.mustFetch(t, tcSegURL(tcAVFixture, k, token)),
			fmt.Sprintf("stopped-%02d.ts", k+1))
		if got.packets != want[k].packets {
			t.Errorf("segment %d has %d video packets, want %d (a stopping run's partial segment was stored)",
				k+1, got.packets, want[k].packets)
		}
		if got.dur < 0.9*grid {
			t.Errorf("segment %d lasts %.3f s, want about %.3f s (a stopping run's partial segment was stored)",
				k+1, got.dur, grid)
		}
		// A segment produced by a run started cold at k must begin on the
		// grid; a partial one may begin anywhere.
		wantFirst := float64(tcBaseOffsetMS)/1000 + float64(k*tcAVGridMS)/1000
		if d := got.first - wantFirst; d < -0.001 || d > 0.020 {
			t.Errorf("segment %d starts at %.6f s, want %.3f s (a stopping run's partial segment was stored)",
				k+1, got.first, wantFirst)
		}
		t.Logf("segment %d: %d packets, span %.3f to %.3f s", k+1, got.packets, got.first, got.first+got.dur)
	}
}
