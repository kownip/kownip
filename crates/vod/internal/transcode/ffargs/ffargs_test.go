package ffargs

import (
	"bytes"
	"io"
	"math"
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

// The golden argv is written out by hand from plan §6, not produced by Build,
// so that the test checks Build against the plan. Each want string is split on
// spaces; no argument in these jobs contains a space, so the split recovers
// the exact elements. <IN> and <OUT> stand for the loopback URLs.
const (
	inURL  = "http://127.0.0.1:9000/in/abc"
	outURL = "http://127.0.0.1:9000/out/abc"
)

func TestBuildGolden(t *testing.T) {
	cases := []struct {
		name string
		job  Job
		want string
	}{
		{
			name: "K0 audio, no burn, no downscale, default bitrate",
			job: Job{
				FFmpeg: "ffmpeg", InputURL: inURL, StartSegment: 0, SegmentMS: 4000,
				VideoPos: 0, AudioPos: 1, BurnPos: -1,
				SrcWidth: 1280, SrcHeight: 720,
				Spec: spec.Spec{VideoCodec: "h264"}, Preset: "veryfast",
				OutputBase: outURL,
			},
			want: "ffmpeg -hide_banner -nostdin -loglevel error -y " +
				"-reconnect 1 -reconnect_on_network_error 1 -reconnect_delay_max 5 -i <IN> " +
				"-map 0:0 -vf format=yuv420p -map 0:1 " +
				"-c:v libx264 -preset veryfast -profile:v high -level:v 4.1 -crf 21 " +
				"-maxrate 4000000 -bufsize 8000000 -sc_threshold 0 " +
				"-force_key_frames expr:gte(t,n_forced*4.000) " +
				"-c:a aac -ac 2 -b:a 160k " +
				"-output_ts_offset 10.000 -muxdelay 0 -muxpreload 0 " +
				"-f hls -hls_time 4.000 -hls_list_size 0 -hls_playlist_type event " +
				"-hls_segment_type mpegts -method PUT -http_persistent 1 -start_number 0 " +
				"-hls_segment_filename <OUT>/seg-%d.ts <OUT>/ffmpeg.m3u8",
		},
		{
			name: "K1 audio, downscale 1080 to 720, explicit bitrate, threads",
			job: Job{
				FFmpeg: "ffmpeg", InputURL: inURL, StartSegment: 1, SegmentMS: 4000,
				VideoPos: 0, AudioPos: 1, BurnPos: -1,
				SrcWidth: 1920, SrcHeight: 1080,
				Spec: spec.Spec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3_000_000}, Preset: "veryfast",
				Threads: 4, OutputBase: outURL,
			},
			want: "ffmpeg -hide_banner -nostdin -loglevel error -y -threads 4 " +
				"-ss 4.000 -reconnect 1 -reconnect_on_network_error 1 -reconnect_delay_max 5 -i <IN> " +
				"-map 0:0 -vf scale=w=-2:h=720:flags=bicubic,format=yuv420p -map 0:1 " +
				"-c:v libx264 -preset veryfast -profile:v high -level:v 4.1 -crf 21 " +
				"-maxrate 3000000 -bufsize 6000000 -sc_threshold 0 " +
				"-force_key_frames expr:gte(t,n_forced*4.000) " +
				"-c:a aac -ac 2 -b:a 160k " +
				"-output_ts_offset 14.000 -muxdelay 0 -muxpreload 0 " +
				"-f hls -hls_time 4.000 -hls_list_size 0 -hls_playlist_type event " +
				"-hls_segment_type mpegts -method PUT -http_persistent 1 -start_number 1 " +
				"-hls_segment_filename <OUT>/seg-%d.ts <OUT>/ffmpeg.m3u8",
		},
		{
			name: "K0 no audio, burn-in with downscale",
			job: Job{
				FFmpeg: "ffmpeg", InputURL: inURL, StartSegment: 0, SegmentMS: 4000,
				VideoPos: 0, AudioPos: -1, BurnPos: 3,
				SrcWidth: 1920, SrcHeight: 1080,
				Spec: spec.Spec{VideoCodec: "h264", MaxHeight: 720, BurnSubtitle: 2}, Preset: "veryfast",
				OutputBase: outURL,
			},
			want: "ffmpeg -hide_banner -nostdin -loglevel error -y " +
				"-reconnect 1 -reconnect_on_network_error 1 -reconnect_delay_max 5 -i <IN> " +
				"-filter_complex [0:0][0:3]overlay=eof_action=pass[ov];[ov]scale=w=-2:h=720:flags=bicubic,format=yuv420p[v] " +
				"-map [v] " +
				"-c:v libx264 -preset veryfast -profile:v high -level:v 4.1 -crf 21 " +
				"-maxrate 4000000 -bufsize 8000000 -sc_threshold 0 " +
				"-force_key_frames expr:gte(t,n_forced*4.000) " +
				"-output_ts_offset 10.000 -muxdelay 0 -muxpreload 0 " +
				"-f hls -hls_time 4.000 -hls_list_size 0 -hls_playlist_type event " +
				"-hls_segment_type mpegts -method PUT -http_persistent 1 -start_number 0 " +
				"-hls_segment_filename <OUT>/seg-%d.ts <OUT>/ffmpeg.m3u8",
		},
		{
			name: "K2 audio, burn-in, no downscale of 2160 (level 5.1), 2 s segments",
			job: Job{
				FFmpeg: "ffmpeg", InputURL: inURL, StartSegment: 2, SegmentMS: 2000,
				VideoPos: 0, AudioPos: 1, BurnPos: 2,
				SrcWidth: 3840, SrcHeight: 2160,
				Spec: spec.Spec{VideoCodec: "h264", BurnSubtitle: 1}, Preset: "medium",
				OutputBase: outURL,
			},
			want: "ffmpeg -hide_banner -nostdin -loglevel error -y " +
				"-ss 4.000 -reconnect 1 -reconnect_on_network_error 1 -reconnect_delay_max 5 -i <IN> " +
				"-filter_complex [0:0][0:2]overlay=eof_action=pass[ov];[ov]format=yuv420p[v] " +
				"-map [v] -map 0:1 " +
				"-c:v libx264 -preset medium -profile:v high -level:v 5.1 -crf 21 " +
				"-maxrate 20000000 -bufsize 40000000 -sc_threshold 0 " +
				"-force_key_frames expr:gte(t,n_forced*2.000) " +
				"-c:a aac -ac 2 -b:a 160k " +
				"-output_ts_offset 14.000 -muxdelay 0 -muxpreload 0 " +
				"-f hls -hls_time 2.000 -hls_list_size 0 -hls_playlist_type event " +
				"-hls_segment_type mpegts -method PUT -http_persistent 1 -start_number 2 " +
				"-hls_segment_filename <OUT>/seg-%d.ts <OUT>/ffmpeg.m3u8",
		},
		{
			name: "K0 no audio, nonzero container positions, 480 default bitrate",
			job: Job{
				FFmpeg: "ffmpeg", InputURL: inURL, StartSegment: 0, SegmentMS: 4000,
				VideoPos: 2, AudioPos: -1, BurnPos: -1,
				SrcWidth: 720, SrcHeight: 480,
				Spec: spec.Spec{VideoCodec: "h264"}, Preset: "veryfast",
				OutputBase: outURL,
			},
			want: "ffmpeg -hide_banner -nostdin -loglevel error -y " +
				"-reconnect 1 -reconnect_on_network_error 1 -reconnect_delay_max 5 -i <IN> " +
				"-map 0:2 -vf format=yuv420p " +
				"-c:v libx264 -preset veryfast -profile:v high -level:v 4.1 -crf 21 " +
				"-maxrate 1500000 -bufsize 3000000 -sc_threshold 0 " +
				"-force_key_frames expr:gte(t,n_forced*4.000) " +
				"-output_ts_offset 10.000 -muxdelay 0 -muxpreload 0 " +
				"-f hls -hls_time 4.000 -hls_list_size 0 -hls_playlist_type event " +
				"-hls_segment_type mpegts -method PUT -http_persistent 1 -start_number 0 " +
				"-hls_segment_filename <OUT>/seg-%d.ts <OUT>/ffmpeg.m3u8",
		},
		{
			name: "K1 audio, 1080 at MaxHeight 1080 (no downscale), 2.5 s segments",
			job: Job{
				FFmpeg: "ffmpeg", InputURL: inURL, StartSegment: 1, SegmentMS: 2500,
				VideoPos: 0, AudioPos: 1, BurnPos: -1,
				SrcWidth: 1920, SrcHeight: 1080,
				Spec: spec.Spec{VideoCodec: "h264", MaxHeight: 1080}, Preset: "veryfast",
				OutputBase: outURL,
			},
			want: "ffmpeg -hide_banner -nostdin -loglevel error -y " +
				"-ss 2.500 -reconnect 1 -reconnect_on_network_error 1 -reconnect_delay_max 5 -i <IN> " +
				"-map 0:0 -vf format=yuv420p -map 0:1 " +
				"-c:v libx264 -preset veryfast -profile:v high -level:v 4.1 -crf 21 " +
				"-maxrate 8000000 -bufsize 16000000 -sc_threshold 0 " +
				"-force_key_frames expr:gte(t,n_forced*2.500) " +
				"-c:a aac -ac 2 -b:a 160k " +
				"-output_ts_offset 12.500 -muxdelay 0 -muxpreload 0 " +
				"-f hls -hls_time 2.500 -hls_list_size 0 -hls_playlist_type event " +
				"-hls_segment_type mpegts -method PUT -http_persistent 1 -start_number 1 " +
				"-hls_segment_filename <OUT>/seg-%d.ts <OUT>/ffmpeg.m3u8",
		},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			got := Build(c.job)
			want := strings.Fields(strings.NewReplacer("<IN>", inURL, "<OUT>", outURL).Replace(c.want))
			if !slices.Equal(got, want) {
				t.Errorf("Build argv differs\n got: %q\nwant: %q", got, want)
			}
		})
	}
}

// The fMP4 golden argv is the TS argv with the container flags of plan T10 in
// place of -hls_segment_type mpegts, and .m4s segment names. Written out by hand
// for the same reason as the TS table.
func TestBuildGoldenFMP4(t *testing.T) {
	cases := []struct {
		name string
		job  Job
		want string
	}{
		{
			name: "K0 audio, no burn, no downscale, default bitrate",
			job: Job{
				FFmpeg: "ffmpeg", InputURL: inURL, StartSegment: 0, SegmentMS: 4000,
				VideoPos: 0, AudioPos: 1, BurnPos: -1,
				SrcWidth: 1280, SrcHeight: 720,
				Spec: spec.Spec{VideoCodec: "h264"}, Preset: "veryfast",
				OutputBase: outURL, FMP4: true,
			},
			want: "ffmpeg -hide_banner -nostdin -loglevel error -y " +
				"-reconnect 1 -reconnect_on_network_error 1 -reconnect_delay_max 5 -i <IN> " +
				"-map 0:0 -vf format=yuv420p -map 0:1 " +
				"-c:v libx264 -preset veryfast -profile:v high -level:v 4.1 -crf 21 " +
				"-maxrate 4000000 -bufsize 8000000 -sc_threshold 0 " +
				"-force_key_frames expr:gte(t,n_forced*4.000) " +
				"-c:a aac -ac 2 -b:a 160k " +
				"-output_ts_offset 10.000 -muxdelay 0 -muxpreload 0 " +
				"-f hls -hls_time 4.000 -hls_list_size 0 -hls_playlist_type event " +
				"-hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 " +
				"-hls_segment_options movflags=+frag_discont+negative_cts_offsets " +
				"-method PUT -http_persistent 1 -start_number 0 " +
				"-hls_segment_filename <OUT>/seg-%d.m4s <OUT>/ffmpeg.m3u8",
		},
		{
			name: "K1 audio, downscale 1080 to 720, threads",
			job: Job{
				FFmpeg: "ffmpeg", InputURL: inURL, StartSegment: 1, SegmentMS: 4000,
				VideoPos: 0, AudioPos: 1, BurnPos: -1,
				SrcWidth: 1920, SrcHeight: 1080,
				Spec: spec.Spec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3_000_000}, Preset: "veryfast",
				Threads: 4, OutputBase: outURL, FMP4: true,
			},
			want: "ffmpeg -hide_banner -nostdin -loglevel error -y -threads 4 " +
				"-ss 4.000 -reconnect 1 -reconnect_on_network_error 1 -reconnect_delay_max 5 -i <IN> " +
				"-map 0:0 -vf scale=w=-2:h=720:flags=bicubic,format=yuv420p -map 0:1 " +
				"-c:v libx264 -preset veryfast -profile:v high -level:v 4.1 -crf 21 " +
				"-maxrate 3000000 -bufsize 6000000 -sc_threshold 0 " +
				"-force_key_frames expr:gte(t,n_forced*4.000) " +
				"-c:a aac -ac 2 -b:a 160k " +
				"-output_ts_offset 14.000 -muxdelay 0 -muxpreload 0 " +
				"-f hls -hls_time 4.000 -hls_list_size 0 -hls_playlist_type event " +
				"-hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 " +
				"-hls_segment_options movflags=+frag_discont+negative_cts_offsets " +
				"-method PUT -http_persistent 1 -start_number 1 " +
				"-hls_segment_filename <OUT>/seg-%d.m4s <OUT>/ffmpeg.m3u8",
		},
		{
			name: "K0 no audio, burn-in with downscale",
			job: Job{
				FFmpeg: "ffmpeg", InputURL: inURL, StartSegment: 0, SegmentMS: 4000,
				VideoPos: 0, AudioPos: -1, BurnPos: 3,
				SrcWidth: 1920, SrcHeight: 1080,
				Spec: spec.Spec{VideoCodec: "h264", MaxHeight: 720, BurnSubtitle: 2}, Preset: "veryfast",
				OutputBase: outURL, FMP4: true,
			},
			want: "ffmpeg -hide_banner -nostdin -loglevel error -y " +
				"-reconnect 1 -reconnect_on_network_error 1 -reconnect_delay_max 5 -i <IN> " +
				"-filter_complex [0:0][0:3]overlay=eof_action=pass[ov];[ov]scale=w=-2:h=720:flags=bicubic,format=yuv420p[v] " +
				"-map [v] " +
				"-c:v libx264 -preset veryfast -profile:v high -level:v 4.1 -crf 21 " +
				"-maxrate 4000000 -bufsize 8000000 -sc_threshold 0 " +
				"-force_key_frames expr:gte(t,n_forced*4.000) " +
				"-output_ts_offset 10.000 -muxdelay 0 -muxpreload 0 " +
				"-f hls -hls_time 4.000 -hls_list_size 0 -hls_playlist_type event " +
				"-hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 " +
				"-hls_segment_options movflags=+frag_discont+negative_cts_offsets " +
				"-method PUT -http_persistent 1 -start_number 0 " +
				"-hls_segment_filename <OUT>/seg-%d.m4s <OUT>/ffmpeg.m3u8",
		},
		{
			name: "K2 audio, burn-in, no downscale of 2160 (level 5.1), 2 s segments",
			job: Job{
				FFmpeg: "ffmpeg", InputURL: inURL, StartSegment: 2, SegmentMS: 2000,
				VideoPos: 0, AudioPos: 1, BurnPos: 2,
				SrcWidth: 3840, SrcHeight: 2160,
				Spec: spec.Spec{VideoCodec: "h264", BurnSubtitle: 1}, Preset: "medium",
				OutputBase: outURL, FMP4: true,
			},
			want: "ffmpeg -hide_banner -nostdin -loglevel error -y " +
				"-ss 4.000 -reconnect 1 -reconnect_on_network_error 1 -reconnect_delay_max 5 -i <IN> " +
				"-filter_complex [0:0][0:2]overlay=eof_action=pass[ov];[ov]format=yuv420p[v] " +
				"-map [v] -map 0:1 " +
				"-c:v libx264 -preset medium -profile:v high -level:v 5.1 -crf 21 " +
				"-maxrate 20000000 -bufsize 40000000 -sc_threshold 0 " +
				"-force_key_frames expr:gte(t,n_forced*2.000) " +
				"-c:a aac -ac 2 -b:a 160k " +
				"-output_ts_offset 14.000 -muxdelay 0 -muxpreload 0 " +
				"-f hls -hls_time 2.000 -hls_list_size 0 -hls_playlist_type event " +
				"-hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 " +
				"-hls_segment_options movflags=+frag_discont+negative_cts_offsets " +
				"-method PUT -http_persistent 1 -start_number 2 " +
				"-hls_segment_filename <OUT>/seg-%d.m4s <OUT>/ffmpeg.m3u8",
		},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			got := Build(c.job)
			want := strings.Fields(strings.NewReplacer("<IN>", inURL, "<OUT>", outURL).Replace(c.want))
			if !slices.Equal(got, want) {
				t.Errorf("Build argv differs\n got: %q\nwant: %q", got, want)
			}
		})
	}
}

// fingerprintJob is the job Fingerprint is pinned with: every field that must
// change the fingerprint is set to something non-default.
func fingerprintJob() Job {
	return Job{
		FFmpeg: "/usr/local/bin/ffmpeg", InputURL: inURL, StartSegment: 0, SegmentMS: 4000,
		VideoPos: 0, AudioPos: 1, BurnPos: -1,
		SrcWidth: 1280, SrcHeight: 720,
		Spec: spec.Spec{VideoCodec: "h264", MaxHeight: 720}, Preset: "veryfast",
		Threads: 4, OutputBase: outURL, FMP4: true,
	}
}

// TestFingerprint pins the two properties the init cache relies on: a run at any
// start segment of one stream has the same fingerprint, and every setting that
// changes the init produces a new one (plan T10, TG10 d).
func TestFingerprint(t *testing.T) {
	base := Fingerprint(fingerprintJob())

	other := fingerprintJob()
	other.StartSegment = 7
	other.InputURL = "http://127.0.0.1:9000/in/other"
	other.OutputBase = "http://127.0.0.1:9000/out/other"
	if got := Fingerprint(other); got != base {
		t.Errorf("fingerprint changed with the start segment or the URLs: %s, want %s", got, base)
	}
	if len(base) != 64 {
		t.Errorf("fingerprint %q is not a hex SHA-256", base)
	}

	cases := map[string]func(*Job){
		"preset": func(j *Job) { j.Preset = "medium" },
		"MaxHeight": func(j *Job) {
			j.Spec.MaxHeight = 480
		},
		"bitrate":         func(j *Job) { j.Spec.MaxBitrateBPS = 1_000_000 },
		"threads":         func(j *Job) { j.Threads = 0 },
		"FMP4":            func(j *Job) { j.FMP4 = false },
		"audio off":       func(j *Job) { j.AudioPos = -1 },
		"burn-in":         func(j *Job) { j.BurnPos = 2; j.Spec.BurnSubtitle = 1 },
		"source geometry": func(j *Job) { j.SrcWidth, j.SrcHeight = 1920, 1080 },
	}
	for name, mutate := range cases {
		j := fingerprintJob()
		mutate(&j)
		if got := Fingerprint(j); got == base {
			t.Errorf("%s: fingerprint unchanged", name)
		}
	}
}

func TestSecs(t *testing.T) {
	cases := map[uint64]string{
		0:     "0.000",
		500:   "0.500",
		2500:  "2.500",
		4000:  "4.000",
		61234: "61.234",
	}
	for ms, want := range cases {
		if got := secs(ms); got != want {
			t.Errorf("secs(%d) = %q, want %q", ms, got, want)
		}
	}
}

// TestSmokeSegmentsOnGrid runs the real ffmpeg with Build's argv and checks the
// plan's measured facts (§3.3, §3.4): the output timestamps carry the base
// offset, and every uploaded segment starts on its grid position with one
// keyframe at its start. This pins D4 and D5.
func TestSmokeSegmentsOnGrid(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not installed")
	}
	dir := t.TempDir()
	src := filepath.Join(dir, "src.mp4")
	gen := exec.Command(ffmpeg, "-hide_banner", "-loglevel", "error",
		"-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=30",
		"-f", "lavfi", "-i", "sine",
		"-t", "12", "-c:v", "libx264", "-c:a", "aac", src)
	if out, err := gen.CombinedOutput(); err != nil {
		t.Fatalf("generate source: %v\n%s", err, out)
	}
	// Plan §12 T2 says to pass the file path. ffmpeg 8.1 rejects -reconnect
	// for a local file (exit 8, "Option reconnect not found"), and Build must
	// emit -reconnect per §6. So the source is served over HTTP with Range
	// support, which is what D2 does in production.
	in := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.ServeFile(w, r, src)
	}))
	defer in.Close()

	// Plan §3.3 values: seg-N starts at 10 + 4N seconds in output time.
	cases := []struct {
		name  string
		start int
		want  map[string]float64 // segment file name to expected first video PTS
	}{
		{"from 0", 0, map[string]float64{"seg-0.ts": 10, "seg-1.ts": 14, "seg-2.ts": 18}},
		{"from segment 1", 1, map[string]float64{"seg-1.ts": 14, "seg-2.ts": 18}},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			var mu sync.Mutex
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
				mu.Lock()
				got[path.Base(r.URL.Path)] = body
				mu.Unlock()
			}))
			defer srv.Close()

			argv := Build(Job{
				FFmpeg: ffmpeg, InputURL: in.URL + "/in/smoke", StartSegment: c.start, SegmentMS: 4000,
				VideoPos: 0, AudioPos: 1, BurnPos: -1,
				SrcWidth: 1280, SrcHeight: 720,
				Spec: spec.Spec{VideoCodec: "h264"}, Preset: "veryfast",
				OutputBase: srv.URL + "/out/smoke",
			})
			if out, err := exec.Command(argv[0], argv[1:]...).CombinedOutput(); err != nil {
				t.Fatalf("ffmpeg: %v\n%s", err, out)
			}

			mu.Lock()
			defer mu.Unlock()
			var names []string
			for name := range got {
				if strings.HasPrefix(name, "seg-") {
					names = append(names, name)
				}
			}
			slices.Sort(names)
			var wantNames []string
			for name := range c.want {
				wantNames = append(wantNames, name)
			}
			slices.Sort(wantNames)
			if !slices.Equal(names, wantNames) {
				t.Fatalf("uploaded segments %v, want %v", names, wantNames)
			}

			for name, wantPTS := range c.want {
				checkSegment(t, dir, name, got[name], wantPTS)
			}
		})
	}
}

// TestSmokeFMP4Uploads runs the real ffmpeg with the fMP4 argv and checks the
// upload protocol the session depends on (plan T10, docs/backlog.md B6c): a run
// PUTs init.mp4 before its first segment, the init of a run started at K is
// byte-identical to the one from a run started at 0, so one init serves every
// run, and every segment starts with an ISO BMFF box header. ffmpeg is part of
// the build's test requirements here: without it this test fails, it does not
// skip, because it is the only real-encoder check of the init.
func TestSmokeFMP4Uploads(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Fatalf("ffmpeg not installed: %v", err)
	}
	dir := t.TempDir()
	src := filepath.Join(dir, "src.mp4")
	gen := exec.Command(ffmpeg, "-hide_banner", "-loglevel", "error",
		"-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=30",
		"-f", "lavfi", "-i", "sine",
		"-t", "12", "-c:v", "libx264", "-c:a", "aac", src)
	if out, err := gen.CombinedOutput(); err != nil {
		t.Fatalf("generate source: %v\n%s", err, out)
	}
	// Same reason as TestSmokeSegmentsOnGrid: Build emits -reconnect, which
	// ffmpeg 8.1 rejects for a local path.
	in := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.ServeFile(w, r, src)
	}))
	defer in.Close()

	cases := []struct {
		name  string
		start int
		segs  []string
	}{
		{"from 0", 0, []string{"seg-0.m4s", "seg-1.m4s", "seg-2.m4s"}},
		{"from segment 1", 1, []string{"seg-1.m4s", "seg-2.m4s"}},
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

			argv := Build(Job{
				FFmpeg: ffmpeg, InputURL: in.URL + "/in/smoke", StartSegment: c.start, SegmentMS: 4000,
				VideoPos: 0, AudioPos: 1, BurnPos: -1,
				SrcWidth: 1280, SrcHeight: 720,
				Spec: spec.Spec{VideoCodec: "h264"}, Preset: "veryfast",
				OutputBase: srv.URL + "/out/smoke", FMP4: true,
			})
			if out, err := exec.Command(argv[0], argv[1:]...).CombinedOutput(); err != nil {
				t.Fatalf("ffmpeg: %v\n%s", err, out)
			}

			mu.Lock()
			defer mu.Unlock()
			if len(order) == 0 {
				t.Fatal("ffmpeg uploaded nothing")
			}
			if order[0] != "init.mp4" {
				t.Errorf("first upload = %q, want init.mp4", order[0])
			}
			for _, name := range order {
				switch {
				case name == "init.mp4", name == "ffmpeg.m3u8":
				case strings.HasPrefix(name, "seg-") && strings.HasSuffix(name, ".m4s"):
				default:
					t.Errorf("upload %q is neither init.mp4 nor seg-N.m4s nor ffmpeg.m3u8", name)
				}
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
			for _, name := range c.segs {
				if box := firstBox(got[name]); box != "styp" && box != "moof" {
					t.Errorf("%s starts with box %q, want styp or moof", name, box)
				}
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

// firstBox returns the type of the first ISO BMFF box in b, or "" if b cannot
// hold one.
func firstBox(b []byte) string {
	if len(b) < 8 {
		return ""
	}
	return string(b[4:8])
}

// checkSegment writes one uploaded segment to dir and asks ffprobe for its
// video packets. The first video PTS must be wantPTS within 1 ms (plan §3.3),
// and exactly one packet is a keyframe, the one at the segment start.
func checkSegment(t *testing.T, dir, name string, data []byte, wantPTS float64) {
	t.Helper()
	ffprobe, err := exec.LookPath("ffprobe")
	if err != nil {
		t.Fatalf("ffprobe not found next to ffmpeg: %v", err)
	}
	file := filepath.Join(dir, "probe-"+name)
	if err := os.WriteFile(file, data, 0o600); err != nil {
		t.Fatal(err)
	}
	out, err := exec.Command(ffprobe, "-v", "error", "-select_streams", "v:0",
		"-show_entries", "packet=pts_time,flags", "-of", "csv=p=0", file).Output()
	if err != nil {
		t.Fatalf("%s: ffprobe: %v", name, err)
	}

	minPTS := math.Inf(1)
	var keyPTS []float64
	for _, line := range strings.Split(strings.TrimSpace(string(out)), "\n") {
		// ffprobe ends each csv line with a comma, so the flags are the second
		// field and there may be a third, empty one.
		fields := strings.Split(line, ",")
		if len(fields) < 2 {
			t.Fatalf("%s: unexpected ffprobe line %q", name, line)
		}
		pts, err := strconv.ParseFloat(fields[0], 64)
		if err != nil {
			t.Fatalf("%s: pts %q: %v", name, fields[0], err)
		}
		minPTS = math.Min(minPTS, pts)
		if strings.Contains(fields[1], "K") {
			keyPTS = append(keyPTS, pts)
		}
	}
	if math.Abs(minPTS-wantPTS) > 0.001 {
		t.Errorf("%s: first video PTS %.6f, want %.3f", name, minPTS, wantPTS)
	}
	if len(keyPTS) != 1 {
		t.Errorf("%s: %d keyframes, want 1 at the segment start", name, len(keyPTS))
	} else if math.Abs(keyPTS[0]-wantPTS) > 0.001 {
		t.Errorf("%s: keyframe at %.6f, want %.3f", name, keyPTS[0], wantPTS)
	}
}
