package session

import (
	"context"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/vod/internal/transcode/loopback"
	"github.com/kownip/vod/internal/transcode/spec"
	"github.com/kownip/vod/internal/transcode/store"
)

// realFFmpeg returns the ffmpeg and ffprobe binaries. Without ffmpeg the test is
// skipped; ffprobe ships with ffmpeg, so its absence is a broken install.
func realFFmpeg(t *testing.T) (ffmpeg, ffprobe string) {
	t.Helper()
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not installed")
	}
	ffprobe, err = exec.LookPath("ffprobe")
	if err != nil {
		t.Fatalf("ffmpeg is installed but ffprobe is not: %v", err)
	}
	return ffmpeg, ffprobe
}

// makeSource writes a 12 s 320x180 H.264/AAC file with a keyframe every second
// and moov at the end, the layout that ffmpeg cannot read from a pipe (plan §3.1).
func makeSource(t *testing.T, ffmpeg string) []byte {
	t.Helper()
	path := filepath.Join(t.TempDir(), "src.mp4")
	cmd := exec.Command(ffmpeg, "-hide_banner", "-loglevel", "error", "-y",
		"-f", "lavfi", "-i", "testsrc2=size=320x180:rate=25",
		"-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000",
		"-t", "12", "-map", "0:v", "-map", "1:a",
		"-c:v", "libx264", "-preset", "ultrafast", "-g", "25", "-keyint_min", "25", "-sc_threshold", "0",
		"-c:a", "aac", "-b:a", "128k", path)
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("make source: %v\n%s", err, out)
	}
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	return data
}

// firstVideoPacket returns the PTS in seconds and the flags (K for a keyframe)
// of the first video packet of a transport stream segment.
func firstVideoPacket(t *testing.T, ffprobe string, seg []byte) (float64, string) {
	t.Helper()
	path := filepath.Join(t.TempDir(), "seg.ts")
	if err := os.WriteFile(path, seg, 0o644); err != nil {
		t.Fatal(err)
	}
	out, err := exec.Command(ffprobe, "-v", "error", "-select_streams", "v:0",
		"-show_entries", "packet=pts_time,flags", "-of", "csv=p=0", path).Output()
	if err != nil {
		t.Fatalf("ffprobe: %v", err)
	}
	line, _, _ := strings.Cut(strings.TrimSpace(string(out)), "\n")
	pts, flags, ok := strings.Cut(line, ",")
	if !ok {
		t.Fatalf("ffprobe line %q", line)
	}
	v, err := strconv.ParseFloat(pts, 64)
	if err != nil {
		t.Fatalf("pts %q: %v", pts, err)
	}
	return v, flags
}

// TestRealFFmpegSegmentsSplice runs the real encoder through the real loopback
// server and the real cache. A run from 0 and a run that starts at segment 2 must
// put the same first video packet on the grid: 10 + 4k seconds, on a keyframe.
func TestRealFFmpegSegmentsSplice(t *testing.T) {
	ffmpeg, ffprobe := realFFmpeg(t)
	data := makeSource(t, ffmpeg)

	forEachStorage(t, func(t *testing.T, storage string) {
		srv, err := loopback.New(discardLogger())
		if err != nil {
			t.Fatal(err)
		}
		defer srv.Close()
		cache := newCache(t, storage)

		var mu sync.Mutex
		var events []Event
		m, err := New(Config{
			FFmpeg:   ffmpeg,
			Cache:    cache,
			Preset:   "ultrafast",
			Loopback: srv,
			Logger:   discardLogger(),
			OnEvent: func(e Event) {
				mu.Lock()
				events = append(events, e)
				mu.Unlock()
			},
		})
		if err != nil {
			t.Fatal(err)
		}
		open := func(context.Context) (loopback.File, time.Time, func(), error) {
			return memFile(data), time.Now(), func() {}, nil
		}
		key := StreamKey{
			ID: "real-1", Version: "v1",
			Spec:       spec.Spec{VideoCodec: "h264"},
			VideoPos:   0,
			AudioPos:   1,
			BurnPos:    -1,
			SrcWidth:   320,
			SrcHeight:  180,
			SegmentMS:  4000,
			DurationMS: 12_000,
		}

		// A viewer who plays from the start: one run, segments 0 to 2.
		for k := 0; k < key.Segments(); k++ {
			seg, err := m.Segment(context.Background(), key, open, k)
			if err != nil {
				t.Fatalf("segment %d: %v", k, err)
			}
			b := readSegment(t, seg)
			pts, flags := firstVideoPacket(t, ffprobe, b)
			if want := 10 + 4*float64(k); pts < want-0.001 || pts > want+0.001 || !strings.HasPrefix(flags, "K") {
				t.Fatalf("segment %d from run at 0: first packet at %.3f flags %q, want keyframe at %.3f", k, pts, flags, want)
			}
		}

		// A viewer who seeks straight to segment 2 gets a run that starts there,
		// and its output must sit on the same grid.
		seek := key
		seek.ID = "real-2"
		seg, err := m.Segment(context.Background(), seek, open, 2)
		if err != nil {
			t.Fatalf("seek to segment 2: %v", err)
		}
		pts, flags := firstVideoPacket(t, ffprobe, readSegment(t, seg))
		if pts < 18-0.001 || pts > 18+0.001 || !strings.HasPrefix(flags, "K") {
			t.Fatalf("seek segment 2: first packet at %.3f flags %q, want keyframe at 18", pts, flags)
		}

		ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		defer cancel()
		if err := m.Close(ctx); err != nil {
			t.Fatalf("Close: %v", err)
		}
		mu.Lock()
		defer mu.Unlock()
		starts, ends := 0, 0
		for _, e := range events {
			switch e.Kind {
			case "start":
				starts++
			case "end":
				ends++
				if e.Reason != "finished" && e.Reason != "closed" {
					t.Errorf("run %d ended with %q", e.RunID, e.Reason)
				}
			}
		}
		if starts != 2 || ends != 2 {
			t.Fatalf("events: %d starts, %d ends; want 2 and 2", starts, ends)
		}
	})
}

func readSegment(t *testing.T, seg store.Segment) []byte {
	t.Helper()
	b, err := io.ReadAll(seg)
	if err != nil {
		t.Fatalf("read segment: %v", err)
	}
	if err := seg.Close(); err != nil {
		t.Fatalf("close segment: %v", err)
	}
	return b
}
