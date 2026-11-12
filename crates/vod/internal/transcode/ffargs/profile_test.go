package ffargs

import (
	"strings"
	"testing"

	"github.com/kownip/vod/internal/transcode/spec"
)

func vtJob() Job {
	return Job{
		FFmpeg: "ffmpeg", InputURL: inURL, StartSegment: 3, SegmentMS: 4000,
		VideoPos: 0, AudioPos: 1, BurnPos: -1, SrcWidth: 1920, SrcHeight: 1080,
		Spec: spec.Spec{VideoCodec: "h264", MaxHeight: 720}, Preset: "veryfast",
		OutputBase: outURL, Encoder: Profile{Backend: BackendVideoToolbox},
	}
}

// HG1: the VideoToolbox argv is pinned by hand-written text (plan §6.2, §6.3).
func TestBuildGoldenVideoToolbox(t *testing.T) {
	want := "ffmpeg -hide_banner -nostdin -loglevel error -y -ss 12.000 " +
		"-reconnect 1 -reconnect_on_network_error 1 -reconnect_delay_max 5 -i <IN> " +
		"-map 0:0 -vf scale=w=-2:h=720:flags=bicubic,format=yuv420p -map 0:1 " +
		"-c:v h264_videotoolbox -profile:v high -level:v 4.1 -q:v 65 -allow_sw 0 -bf 0 " +
		"-g 100000 -force_key_frames expr:gte(t,n_forced*4.000) " +
		"-c:a aac -ac 2 -b:a 160k " +
		"-output_ts_offset 22.000 -muxdelay 0 -muxpreload 0 " +
		"-f hls -hls_time 4.000 -hls_list_size 0 -hls_playlist_type event " +
		"-hls_segment_type mpegts -method PUT -http_persistent 1 -start_number 3 " +
		"-hls_segment_filename <OUT>/seg-%d.ts <OUT>/ffmpeg.m3u8"
	want = strings.NewReplacer("<IN>", inURL, "<OUT>", outURL).Replace(want)
	got := strings.Join(Build(vtJob()), " ")
	if got != want {
		t.Errorf("argv mismatch\n got: %s\nwant: %s", got, want)
	}
}

func TestVideoToolboxQOverride(t *testing.T) {
	j := vtJob()
	j.Encoder.Q = 70
	if got := strings.Join(Build(j), " "); !strings.Contains(got, "-q:v 70 ") {
		t.Errorf("Q=70 not used: %s", got)
	}
}

// The encoder decides the fMP4 init, so the fingerprint must move with it (plan
// §6.1), and the software profile must equal the zero value.
func TestFingerprintFollowsEncoder(t *testing.T) {
	sw := vtJob()
	sw.Encoder = Profile{}
	if Fingerprint(sw) == Fingerprint(vtJob()) {
		t.Error("software and videotoolbox share a fingerprint")
	}
	if !Known(BackendSoftware) || !Known(BackendVideoToolbox) || Known("nope") {
		t.Error("Known is wrong")
	}
	if (Profile{}).Hardware() || !(Profile{Backend: BackendVideoToolbox}).Hardware() {
		t.Error("Hardware is wrong")
	}
}
