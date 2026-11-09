package ffargs

import (
	"bytes"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"sync"
	"testing"

	"github.com/kownip/vod/internal/transcode/spec"
)

func TestBuildAudioGolden(t *testing.T) {
	cases := []struct {
		name string
		job  AudioJob
		want string
	}{
		{
			name: "K0, AAC 5.1",
			job: AudioJob{
				FFmpeg: "ffmpeg", InputURL: inURL, StartSegment: 0, SegmentMS: 6000, AudioPos: 1,
				Spec: spec.AudioSpec{Codec: "aac", Channels: 6, BitrateBPS: 384_000}, OutputBase: outURL,
			},
			want: "ffmpeg -hide_banner -nostdin -loglevel error -y " +
				"-reconnect 1 -reconnect_on_network_error 1 -reconnect_delay_max 5 -i <IN> " +
				"-map 0:1 -vn -sn -dn -c:a aac -ac 6 -b:a 384000 " +
				"-output_ts_offset 0.000 " +
				"-f hls -hls_time 6.000 -hls_list_size 0 -hls_playlist_type event " +
				"-hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 " +
				"-hls_segment_options movflags=+frag_discont+negative_cts_offsets " +
				"-method PUT -http_persistent 1 -start_number 0 " +
				"-hls_segment_filename <OUT>/seg-%d.m4s <OUT>/ffmpeg.m3u8",
		},
		{
			name: "K3, E-AC-3, threads",
			job: AudioJob{
				FFmpeg: "ffmpeg", InputURL: inURL, StartSegment: 3, SegmentMS: 6000, AudioPos: 2, Threads: 2,
				Spec: spec.AudioSpec{Codec: "eac3", Channels: 6, BitrateBPS: 640_000}, OutputBase: outURL,
			},
			want: "ffmpeg -hide_banner -nostdin -loglevel error -y -threads 2 " +
				"-ss 18.000 -reconnect 1 -reconnect_on_network_error 1 -reconnect_delay_max 5 -i <IN> " +
				"-map 0:2 -vn -sn -dn -c:a eac3 -ac 6 -b:a 640000 " +
				"-output_ts_offset 18.000 " +
				"-f hls -hls_time 6.000 -hls_list_size 0 -hls_playlist_type event " +
				"-hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 " +
				"-hls_segment_options movflags=+frag_discont+negative_cts_offsets " +
				"-method PUT -http_persistent 1 -start_number 3 " +
				"-hls_segment_filename <OUT>/seg-%d.m4s <OUT>/ffmpeg.m3u8",
		},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			got := strings.Join(BuildAudio(c.job), " ")
			got = strings.ReplaceAll(got, inURL, "<IN>")
			got = strings.ReplaceAll(got, outURL, "<OUT>")
			if got != c.want {
				t.Errorf("argv mismatch\n got: %s\nwant: %s", got, c.want)
			}
		})
	}
}

func TestBuildAudioHasNoVideoPath(t *testing.T) {
	argv := strings.Join(BuildAudio(AudioJob{
		FFmpeg: "ffmpeg", InputURL: inURL, SegmentMS: 6000, AudioPos: 1,
		Spec: spec.AudioSpec{Codec: "aac", Channels: 2, BitrateBPS: 160_000}, OutputBase: outURL,
	}), " ")
	for _, banned := range []string{"libx264", "-vf", "-filter_complex", "-force_key_frames"} {
		if strings.Contains(argv, banned) {
			t.Errorf("audio argv contains %q: %s", banned, argv)
		}
	}
}

// TestSmokeAudioRendition runs the real ffmpeg with BuildAudio's argv on a 5.1
// AC-3 source and checks what the session depends on: the init is uploaded
// first, the init of a run started at K is byte-identical to the one from a
// run started at 0, the segments sit on the fixed grid, and the output is AAC
// with the channels asked for. Like TestSmokeFMP4Uploads it fails, not skips,
// when ffmpeg is missing.
func TestSmokeAudioRendition(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Fatalf("ffmpeg not installed: %v", err)
	}
	ffprobe, err := exec.LookPath("ffprobe")
	if err != nil {
		t.Fatalf("ffprobe not installed: %v", err)
	}
	dir := t.TempDir()
	src := filepath.Join(dir, "src.mkv")
	gen := exec.Command(ffmpeg, "-hide_banner", "-loglevel", "error",
		"-f", "lavfi", "-i", "testsrc2=size=320x180:rate=30",
		"-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000",
		"-t", "20", "-c:v", "libx264", "-c:a", "ac3", "-ac", "6", src)
	if out, err := gen.CombinedOutput(); err != nil {
		t.Fatalf("generate source: %v\n%s", err, out)
	}
	in := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.ServeFile(w, r, src)
	}))
	defer in.Close()

	const segMS = 6000
	cases := []struct {
		name  string
		start int
		segs  []string
	}{
		{"from 0", 0, []string{"seg-0.m4s", "seg-1.m4s", "seg-2.m4s", "seg-3.m4s"}},
		{"from segment 1", 1, []string{"seg-1.m4s", "seg-2.m4s", "seg-3.m4s"}},
	}
	var inits [][]byte
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			var mu sync.Mutex
			var order []string
			got := make(map[string][]byte)
			srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if r.Method != http.MethodPut {
					http.Error(w, "want PUT", http.StatusMethodNotAllowed)
					return
				}
				body, err := io.ReadAll(r.Body)
				if err != nil {
					http.Error(w, err.Error(), http.StatusBadRequest)
					return
				}
				name := path.Base(r.URL.Path)
				mu.Lock()
				order = append(order, name)
				got[name] = body
				mu.Unlock()
			}))
			defer srv.Close()

			argv := BuildAudio(AudioJob{
				FFmpeg: ffmpeg, InputURL: in.URL + "/in/smoke", StartSegment: c.start, SegmentMS: segMS, AudioPos: 1,
				Spec: spec.AudioSpec{Codec: "aac", Channels: 6, BitrateBPS: 384_000}, OutputBase: srv.URL + "/out/smoke",
			})
			if out, err := exec.Command(argv[0], argv[1:]...).CombinedOutput(); err != nil {
				t.Fatalf("ffmpeg: %v\n%s", err, out)
			}

			mu.Lock()
			defer mu.Unlock()
			if len(order) == 0 || order[0] != "init.mp4" {
				t.Fatalf("uploads %v, want init.mp4 first", order)
			}
			var names []string
			for name := range got {
				if strings.HasPrefix(name, "seg-") {
					names = append(names, name)
				}
			}
			slices.Sort(names)
			if !slices.Equal(names, c.segs) {
				t.Fatalf("uploaded segments %v, want %v", names, c.segs)
			}
			// The first segment of the run must start at its grid position, within
			// one AAC frame (1024 samples at 48 kHz is 21.3 ms).
			first := c.segs[0]
			file := filepath.Join(t.TempDir(), "first.mp4")
			if err := os.WriteFile(file, append(append([]byte{}, got["init.mp4"]...), got[first]...), 0o644); err != nil {
				t.Fatal(err)
			}
			out, err := exec.Command(ffprobe, "-v", "error", "-select_streams", "a:0",
				"-show_entries", "stream=codec_name,channels,start_time", "-of", "csv=p=0", file).CombinedOutput()
			if err != nil {
				t.Fatalf("ffprobe: %v\n%s", err, out)
			}
			fields := strings.Split(strings.TrimSpace(string(out)), ",")
			if len(fields) != 3 || fields[0] != "aac" || fields[1] != "6" {
				t.Fatalf("ffprobe = %q, want aac,6,<start>", out)
			}
			start, err := strconv.ParseFloat(fields[2], 64)
			if err != nil {
				t.Fatalf("start_time %q: %v", fields[2], err)
			}
			want := float64(c.start*segMS) / 1000
			if d := start - want; d < -0.05 || d > 0.05 {
				t.Errorf("%s starts at %.3f s, want %.3f s within 50 ms", first, start, want)
			}
			inits = append(inits, got["init.mp4"])
		})
	}
	if len(inits) != len(cases) {
		t.Fatalf("%d init uploads, want %d", len(inits), len(cases))
	}
	if !bytes.Equal(inits[0], inits[1]) {
		t.Errorf("init.mp4 differs between runs started at %d and %d", cases[0].start, cases[1].start)
	}
}

func TestFingerprintAudio(t *testing.T) {
	base := AudioJob{
		FFmpeg: "/usr/bin/ffmpeg", InputURL: inURL, StartSegment: 0, SegmentMS: 6000, AudioPos: 1,
		Spec: spec.AudioSpec{Codec: "aac", Channels: 6, BitrateBPS: 384_000}, OutputBase: outURL,
	}
	want := FingerprintAudio(base)

	moved := base
	moved.StartSegment, moved.InputURL, moved.OutputBase, moved.FFmpeg = 7, "x", "y", "ffmpeg"
	if got := FingerprintAudio(moved); got != want {
		t.Errorf("fingerprint changed with the start, URLs or binary path: %s vs %s", got, want)
	}

	for name, mutate := range map[string]func(*AudioJob){
		"codec":    func(j *AudioJob) { j.Spec.Codec = "eac3" },
		"channels": func(j *AudioJob) { j.Spec.Channels = 2 },
		"bitrate":  func(j *AudioJob) { j.Spec.BitrateBPS = 192_000 },
		"track":    func(j *AudioJob) { j.AudioPos = 2 },
		"grid":     func(j *AudioJob) { j.SegmentMS = 4000 },
	} {
		j := base
		mutate(&j)
		if FingerprintAudio(j) == want {
			t.Errorf("fingerprint ignores a change of %s", name)
		}
	}
}
