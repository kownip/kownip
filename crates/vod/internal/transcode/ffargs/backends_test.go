package ffargs

import (
	"strings"
	"testing"

	"github.com/kownip/vod/internal/transcode/spec"
)

// HG1: golden argv for every backend x codec in upload mode (plan §6). Each want
// is written by hand from §6.2 to §6.4: INIT is the device setup before -i, VF
// the filter chain, ENC the encoder and keyframe flags. The 720p job has no
// downscale, so VF is the pixel-format tail alone.
const (
	gHead = "ffmpeg -hide_banner -nostdin -loglevel error -y "
	gIn   = "-reconnect 1 -reconnect_on_network_error 1 -reconnect_delay_max 5 -i " + inURL + " "
	gTail = "-c:a aac -ac 2 -b:a 160k -output_ts_offset 10.000 -muxdelay 0 -muxpreload 0 " +
		"-f hls -hls_time 4.000 -hls_list_size 0 -hls_playlist_type event " +
		"-hls_segment_type mpegts -method PUT -http_persistent 1 -start_number 0 " +
		"-hls_segment_filename " + outURL + "/seg-%d.ts " + outURL + "/ffmpeg.m3u8"
	gForce = "-g 100000 -force_key_frames expr:gte(t,n_forced*4.000) "
)

func goldenJob(p Profile) Job {
	return Job{
		FFmpeg: "ffmpeg", InputURL: inURL, SegmentMS: 4000, VideoPos: 0, AudioPos: 1, BurnPos: -1,
		SrcWidth: 1280, SrcHeight: 720, Spec: spec.Spec{VideoCodec: "h264"}, Preset: "veryfast",
		OutputBase: outURL, Encoder: p,
	}
}

func TestBuildGoldenBackends(t *testing.T) {
	vaInit := "-init_hw_device vaapi=hw:/dev/dri/renderD128 -filter_hw_device hw "
	qsvInit := "-init_hw_device vaapi=va:/dev/dri/renderD128 -init_hw_device qsv=hw@va -filter_hw_device hw "
	qsvWinInit := "-init_hw_device d3d11va=d3d -init_hw_device qsv=hw@d3d -filter_hw_device hw "
	vaVF := "-map 0:0 -vf format=nv12,hwupload -map 0:1 "
	qsvVF := "-map 0:0 -vf format=nv12,hwupload=extra_hw_frames=64 -map 0:1 "
	swVF := "-map 0:0 -vf format=yuv420p -map 0:1 "
	h264 := "-profile:v high -level:v 4.1 "
	cases := []struct {
		name string
		p    Profile
		want string
	}{
		{"videotoolbox h264", Profile{Backend: BackendVideoToolbox}, gHead + gIn + swVF +
			"-c:v h264_videotoolbox " + h264 + "-q:v 65 -allow_sw 0 -bf 0 " + gForce + gTail},
		{"videotoolbox hevc", Profile{Backend: BackendVideoToolbox, Codec: CodecHEVC}, gHead + gIn + swVF +
			"-c:v hevc_videotoolbox -q:v 65 -allow_sw 0 -bf 0 -tag:v hvc1 " + gForce + gTail},
		{"qsv linux h264", Profile{Backend: BackendQSV}, gHead + qsvInit + gIn + qsvVF +
			"-c:v h264_qsv " + h264 + "-global_quality 23 -maxrate 4000000 -bufsize 8000000 -forced_idr 1 -bf 0 " + gForce + gTail},
		{"qsv linux hevc", Profile{Backend: BackendQSV, Codec: CodecHEVC}, gHead + qsvInit + gIn + qsvVF +
			"-c:v hevc_qsv -global_quality 23 -maxrate 4000000 -bufsize 8000000 -forced_idr 1 -bf 0 -tag:v hvc1 " + gForce + gTail},
		{"qsv linux av1", Profile{Backend: BackendQSV, Codec: CodecAV1}, gHead + qsvInit + gIn + qsvVF +
			"-c:v av1_qsv -global_quality 23 -maxrate 4000000 -bufsize 8000000 -forced_idr 1 -bf 0 " + gForce + gTail},
		{"qsv windows h264", Profile{Backend: BackendQSV, Windows: true}, gHead + qsvWinInit + gIn + qsvVF +
			"-c:v h264_qsv " + h264 + "-global_quality 23 -maxrate 4000000 -bufsize 8000000 -forced_idr 1 -bf 0 " + gForce + gTail},
		{"vaapi intel h264", Profile{Backend: BackendVAAPI}, gHead + vaInit + gIn + vaVF +
			"-c:v h264_vaapi " + h264 + "-rc_mode CQP -global_quality 23 -bf 0 " + gForce + gTail},
		{"vaapi intel hevc", Profile{Backend: BackendVAAPI, Codec: CodecHEVC}, gHead + vaInit + gIn + vaVF +
			"-c:v hevc_vaapi -rc_mode CQP -global_quality 23 -bf 0 -tag:v hvc1 " + gForce + gTail},
		{"vaapi intel av1", Profile{Backend: BackendVAAPI, Codec: CodecAV1}, gHead + vaInit + gIn + vaVF +
			"-c:v av1_vaapi -rc_mode CQP -global_quality 23 -bf 0 " + gForce + gTail},
		{"vaapi amd h264, device override", Profile{Backend: BackendVAAPI, AMD: true, Device: "/dev/dri/renderD129"},
			gHead + "-init_hw_device vaapi=hw:/dev/dri/renderD129 -filter_hw_device hw " + gIn + vaVF +
				"-c:v h264_vaapi " + h264 + "-rc_mode VBR -b:v 4000000 -maxrate 4000000 -bf 0 " + gForce + gTail},
		{"nvenc h264 (no level)", Profile{Backend: BackendNVENC}, gHead + gIn + swVF +
			"-c:v h264_nvenc -profile:v high -rc vbr -cq 23 -b:v 0 -maxrate 4000000 -bufsize 8000000 -forced-idr 1 -bf 0 " + gForce + gTail},
		{"nvenc hevc", Profile{Backend: BackendNVENC, Codec: CodecHEVC}, gHead + gIn + swVF +
			"-c:v hevc_nvenc -rc vbr -cq 23 -b:v 0 -maxrate 4000000 -bufsize 8000000 -forced-idr 1 -bf 0 -tag:v hvc1 " + gForce + gTail},
		{"nvenc av1", Profile{Backend: BackendNVENC, Codec: CodecAV1}, gHead + gIn + swVF +
			"-c:v av1_nvenc -rc vbr -cq 23 -b:v 0 -maxrate 4000000 -bufsize 8000000 -forced-idr 1 -bf 0 " + gForce + gTail},
		{"amf h264", Profile{Backend: BackendAMF}, gHead + gIn + swVF +
			"-c:v h264_amf " + h264 + "-rc qvbr -qvbr_quality_level 23 -maxrate 4000000 -bf 0 " + gForce + gTail},
		{"amf hevc", Profile{Backend: BackendAMF, Codec: CodecHEVC}, gHead + gIn + swVF +
			"-c:v hevc_amf -rc qvbr -qvbr_quality_level 23 -maxrate 4000000 -bf 0 -tag:v hvc1 " + gForce + gTail},
		{"amf av1", Profile{Backend: BackendAMF, Codec: CodecAV1}, gHead + gIn + swVF +
			"-c:v av1_amf -rc qvbr -qvbr_quality_level 23 -maxrate 4000000 -bf 0 " + gForce + gTail},
		{"rkmpp h264", Profile{Backend: BackendRKMPP}, gHead + gIn + swVF +
			"-c:v h264_rkmpp " + h264 + "-b:v 4000000 -maxrate 4000000 -bufsize 8000000 " + gForce + gTail},
		{"rkmpp hevc", Profile{Backend: BackendRKMPP, Codec: CodecHEVC}, gHead + gIn + swVF +
			"-c:v hevc_rkmpp -b:v 4000000 -maxrate 4000000 -bufsize 8000000 " + gForce + gTail},
		{"v4l2m2m h264", Profile{Backend: BackendV4L2M2M}, gHead + gIn + swVF +
			"-c:v h264_v4l2m2m " + h264 + "-b:v 4000000 -maxrate 4000000 -bufsize 8000000 " + gForce + gTail},
	}
	for _, c := range cases {
		got := strings.Join(Build(goldenJob(c.p)), " ")
		if got != c.want {
			t.Errorf("%s\n got: %s\nwant: %s", c.name, got, c.want)
		}
	}
}

// Burn-in in upload mode stays a software overlay and ends in the backend's
// upload tail (plan §6.4).
func TestBuildBurnInUpload(t *testing.T) {
	for b, tail := range map[Backend]string{
		BackendVAAPI:   "[ov]format=nv12,hwupload[v]",
		BackendQSV:     "[ov]format=nv12,hwupload=extra_hw_frames=64[v]",
		BackendNVENC:   "[ov]format=yuv420p[v]",
		BackendAMF:     "[ov]format=yuv420p[v]",
		BackendRKMPP:   "[ov]format=yuv420p[v]",
		BackendV4L2M2M: "[ov]format=yuv420p[v]",
	} {
		j := goldenJob(Profile{Backend: b})
		j.BurnPos = 2
		got := strings.Join(Build(j), " ")
		if !strings.Contains(got, "-filter_complex [0:0][0:2]overlay=eof_action=pass[ov];"+tail[len("[ov]"):]) &&
			!strings.Contains(got, "overlay=eof_action=pass[ov];"+tail) {
			t.Errorf("%s: burn-in chain lacks %q: %s", b, tail, got)
		}
	}
}

func TestSupportedMatrix(t *testing.T) {
	for b, want := range map[Backend][]string{
		BackendVideoToolbox: {CodecH264, CodecHEVC},
		BackendQSV:          {CodecH264, CodecHEVC, CodecAV1},
		BackendVAAPI:        {CodecH264, CodecHEVC, CodecAV1},
		BackendNVENC:        {CodecH264, CodecHEVC, CodecAV1},
		BackendAMF:          {CodecH264, CodecHEVC, CodecAV1},
		BackendRKMPP:        {CodecH264, CodecHEVC},
		BackendV4L2M2M:      {CodecH264},
	} {
		for _, c := range []string{CodecH264, CodecHEVC, CodecAV1} {
			in := false
			for _, w := range want {
				in = in || w == c
			}
			if Supported(b, c) != in {
				t.Errorf("Supported(%s, %s) = %v, want %v", b, c, !in, in)
			}
		}
		if !Known(b) {
			t.Errorf("%s not Known", b)
		}
	}
}

func TestProbeArgsInitAndUpload(t *testing.T) {
	got := strings.Join(ProbeArgs(ProbeJob{FFmpeg: "ffmpeg", SegmentMS: 4000, Segments: 3,
		Encoder: Profile{Backend: BackendVAAPI}, OutDir: "/tmp/p"}), " ")
	for _, w := range []string{"-init_hw_device vaapi=hw:/dev/dri/renderD128 -filter_hw_device hw -f lavfi",
		"-vf format=nv12,hwupload", "-c:v h264_vaapi"} {
		if !strings.Contains(got, w) {
			t.Errorf("probe argv lacks %q: %s", w, got)
		}
	}
}

func TestVideoToolboxFull(t *testing.T) {
	j := Job{FFmpeg: "ffmpeg", InputURL: "http://x/src", SegmentMS: 4000, StartSegment: 2, VideoPos: 0, AudioPos: -1, BurnPos: -1,
		SrcWidth: 1920, SrcHeight: 1080, Spec: spec.Spec{VideoCodec: "h264", MaxHeight: 720},
		OutputBase: "http://x/out/t", Encoder: Profile{Backend: BackendVideoToolbox, Full: true}}
	got := strings.Join(Build(j), " ")
	for _, w := range []string{"-hwaccel videotoolbox -hwaccel_output_format videotoolbox_vld", "-vf scale_vt=w=-2:h=720 ", "-c:v h264_videotoolbox"} {
		if !strings.Contains(got, w) {
			t.Errorf("argv lacks %q:\n%s", w, got)
		}
	}
	if strings.Contains(got, "format=yuv420p") || strings.Contains(got, "scale=w") {
		t.Errorf("software filters in full mode:\n%s", got)
	}
	// No downscale: no -vf at all, frames go straight to the encoder.
	j.Spec.MaxHeight = 1080
	if got := strings.Join(Build(j), " "); strings.Contains(got, "-vf") {
		t.Errorf("-vf with nothing to scale:\n%s", got)
	}
	// A burned-in subtitle needs software frames: the burn path ignores Full
	// for the filter graph.
	j.BurnPos = 3
	j.Spec.MaxHeight = 720
	if got := strings.Join(Build(j), " "); strings.Contains(got, "scale_vt") {
		t.Errorf("scale_vt with burn-in:\n%s", got)
	}
}
