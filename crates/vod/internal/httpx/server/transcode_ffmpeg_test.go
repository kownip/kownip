// Real-ffmpeg check of the transcoded master (B6 T8, plan §6 and §7.7): the
// RESOLUTION and CODECS a -q master advertises must be exactly what ffprobe
// reports for the encoder's segment 1. This pins OutputSize and CodecsAttr
// against the binary, not against our own arithmetic.
package server

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"log/slog"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/transcode/loopback"
	"github.com/kownip/vod/internal/transcode/session"
	"github.com/kownip/vod/internal/transcode/store"
)

// newRealTranscodeRig wires the production session pieces: a real loopback
// server, the real process starter and a memory segment cache.
func newRealTranscodeRig(t *testing.T, dir, ffmpeg string) *transcodeRig {
	t.Helper()
	engine, err := httpx.NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	lb, err := loopback.New(testLogger())
	if err != nil {
		t.Fatal(err)
	}
	cache, err := store.New(store.Config{Storage: "memory", Logger: testLogger()})
	if err != nil {
		_ = lb.Close()
		t.Fatal(err)
	}
	mgr, err := session.New(session.Config{
		FFmpeg:         ffmpeg,
		Cache:          cache,
		Loopback:       lb,
		Logger:         testLogger(),
		IdleTimeout:    10 * time.Second,
		SegmentTimeout: 90 * time.Second,
		ReapInterval:   time.Second,
	})
	if err != nil {
		_ = lb.Close()
		_ = cache.Close()
		t.Fatal(err)
	}
	rig := &transcodeRig{t: t, engine: engine, mgr: mgr}
	rig.handler = NewWithConfig(engine, slog.New(slog.NewTextHandler(io.Discard, nil)), Config{
		OnRequest: func(ev httpx.RequestEvent) {
			rig.mu.Lock()
			rig.events = append(rig.events, ev)
			rig.mu.Unlock()
		},
		Transcode: mgr,
	}).Mux()
	t.Cleanup(func() {
		ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		defer cancel()
		_ = mgr.Close(ctx)
		_ = lb.Close()
		_ = cache.Close()
		_ = engine.Close()
	})
	return rig
}

// ffprobeTranscodeStreams is the subset of ffprobe's per-stream output the
// comparison reads.
type ffprobeTranscodeStream struct {
	CodecType string `json:"codec_type"`
	CodecName string `json:"codec_name"`
	Profile   string `json:"profile"`
	Level     int    `json:"level"`
	Width     int    `json:"width"`
	Height    int    `json:"height"`
}

func ffprobeTranscode(t *testing.T, ffprobe, path string) []ffprobeTranscodeStream {
	t.Helper()
	out, err := exec.Command(ffprobe, "-v", "error",
		"-show_entries", "stream=codec_type,codec_name,profile,level,width,height",
		"-of", "json", path).Output()
	if err != nil {
		t.Fatalf("ffprobe %s: %v", filepath.Base(path), err)
	}
	var parsed struct {
		Streams []ffprobeTranscodeStream `json:"streams"`
	}
	if err := json.Unmarshal(out, &parsed); err != nil {
		t.Fatalf("ffprobe %s: decode: %v", filepath.Base(path), err)
	}
	return parsed.Streams
}

// streamInf returns BANDWIDTH, RESOLUTION and CODECS from the master's single
// #EXT-X-STREAM-INF line.
func streamInf(t *testing.T, master string) (resolution, codecs string) {
	t.Helper()
	var line string
	for _, l := range strings.Split(master, "\n") {
		if strings.HasPrefix(l, "#EXT-X-STREAM-INF:") {
			if line != "" {
				t.Fatalf("master has more than one variant:\n%s", master)
			}
			line = l
		}
	}
	if line == "" {
		t.Fatalf("master has no variant:\n%s", master)
	}
	const resTag, codecTag = "RESOLUTION=", "CODECS=\""
	i := strings.Index(line, resTag)
	if i < 0 {
		t.Fatalf("variant has no RESOLUTION: %s", line)
	}
	resolution = line[i+len(resTag):]
	if j := strings.IndexByte(resolution, ','); j >= 0 {
		resolution = resolution[:j]
	}
	i = strings.Index(line, codecTag)
	if i < 0 {
		t.Fatalf("variant has no CODECS: %s", line)
	}
	codecs = line[i+len(codecTag):]
	if j := strings.IndexByte(codecs, '"'); j >= 0 {
		codecs = codecs[:j]
	}
	return resolution, codecs
}

// TestTranscodeMasterMatchesFFprobe transcodes segment 1 of every corpus
// fixture that can be re-encoded and compares the master's RESOLUTION and
// CODECS with ffprobe's report of the produced bytes.
func TestTranscodeMasterMatchesFFprobe(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	ffprobe, err := exec.LookPath("ffprobe")
	if err != nil {
		t.Fatalf("ffprobe must ship with ffmpeg: %v", err)
	}
	dir := transcodeCorpus(t)
	rig := newRealTranscodeRig(t, dir, ffmpeg)

	// source, audio track number. One spec for all: no height cap and the
	// default bitrate, so RESOLUTION is the source geometry.
	fixtures := []struct {
		name  string
		audio int
	}{
		{"avc_aac.mp4", 1},
		{"avc_aac_faststart.mp4", 1},
		{"hevc_aac.mp4", 1},
		{"avc_ac3.mp4", 1},
		{"vp9_opus.mkv", 1},
		{"avc_aac.mkv", 1},
		{"avc_flac.mkv", 1},
		{"vp9_opus.mp4", 1},
	}
	for _, fx := range fixtures {
		fx := fx
		t.Run(fx.name, func(t *testing.T) {
			masterURL := fmt.Sprintf("/hls/%s/master-v1-a%d-qh0r0.m3u8", fx.name, fx.audio)
			rec := rig.serve("GET", masterURL, "")
			if rec.Code != 200 {
				t.Fatalf("master status %d: %s", rec.Code, rec.Body.String())
			}
			resolution, codecs := streamInf(t, rec.Body.String())

			segURL := fmt.Sprintf("/hls/%s/seg-1-v1-a%d-qh0r0.ts", fx.name, fx.audio)
			rec = rig.serve("GET", segURL, "")
			if rec.Code != 200 {
				t.Fatalf("segment status %d: %s", rec.Code, rec.Body.String())
			}
			path := filepath.Join(t.TempDir(), "seg-1.ts")
			if err := os.WriteFile(path, rec.Body.Bytes(), 0o644); err != nil {
				t.Fatal(err)
			}
			streams := ffprobeTranscode(t, ffprobe, path)
			var video *ffprobeTranscodeStream
			hasAudio := false
			for i := range streams {
				switch streams[i].CodecType {
				case "video":
					video = &streams[i]
				case "audio":
					hasAudio = true
					if streams[i].CodecName != "aac" || streams[i].Profile != "LC" {
						t.Errorf("audio = %s/%s, want aac/LC", streams[i].CodecName, streams[i].Profile)
					}
				}
			}
			if video == nil {
				t.Fatalf("ffprobe reports no video stream in the segment")
			}
			if video.CodecName != "h264" || video.Profile != "High" {
				t.Errorf("video = %s/%s, want h264/High", video.CodecName, video.Profile)
			}
			wantRes := fmt.Sprintf("%dx%d", video.Width, video.Height)
			if resolution != wantRes {
				t.Errorf("RESOLUTION = %q, ffprobe says %q", resolution, wantRes)
			}
			wantCodecs := fmt.Sprintf("avc1.6400%02x", video.Level)
			if hasAudio {
				wantCodecs += ",mp4a.40.2"
			}
			if codecs != wantCodecs {
				t.Errorf("CODECS = %q, ffprobe (level %d, audio %v) says %q",
					codecs, video.Level, hasAudio, wantCodecs)
			}
			if got, want := strings.Contains(codecs, "mp4a.40.2"), hasAudio; got != want {
				t.Errorf("CODECS audio = %v, segment audio = %v", got, want)
			}
		})
	}
}
