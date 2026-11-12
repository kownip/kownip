package ffargs

import (
	"strconv"

	"github.com/kownip/vod/internal/transcode/spec"
)

// Backend names a hardware encoder family (plan §5). The empty value is
// software (libx264) and reproduces the pre-B8 argv byte for byte.
type Backend string

const (
	BackendSoftware     Backend = ""
	BackendVideoToolbox Backend = "videotoolbox"
	BackendQSV          Backend = "qsv"
	BackendVAAPI        Backend = "vaapi"
	BackendNVENC        Backend = "nvenc"
	BackendAMF          Backend = "amf"
	BackendRKMPP        Backend = "rkmpp"
	BackendV4L2M2M      Backend = "v4l2m2m"
)

// Backends lists every backend with a profile, in the plan's §5 order.
var Backends = []Backend{BackendVideoToolbox, BackendQSV, BackendVAAPI, BackendNVENC,
	BackendAMF, BackendRKMPP, BackendV4L2M2M}

// Output codecs a Profile can write (plan §1 item 4).
const (
	CodecH264 = "h264"
	CodecHEVC = "hevc"
	CodecAV1  = "av1"
)

// Profile says how a run encodes (plan §6.1). It is data: the backend, the
// output codec, the device and the constant-quality target of that backend's
// rate control (plan §6.3). Q is calibrated per backend; zero means the
// backend's default.
type Profile struct {
	Backend Backend
	Codec   string // "" = h264
	Q       int
	Device  string // "" = backend default, e.g. /dev/dri/renderD128 or a CUDA index
	Windows bool   // QSV on Windows (D3D11) instead of Linux (VAAPI)
	AMD     bool   // VAAPI on AMD: plain VBR, the quality modes are unreliable there
	// Full decodes and scales on the device as well (plan §6.4 full mode), so
	// frames never reach system memory. Only VideoToolbox has it so far, and
	// never with a burned-in subtitle, which needs software frames.
	Full bool
}

// Hardware reports whether p is not the software profile.
func (p Profile) Hardware() bool { return p.Backend != BackendSoftware }

func (p Profile) codec() string {
	if p.Codec == "" {
		return CodecH264
	}
	return p.Codec
}

// Encoder is the ffmpeg encoder name of p, "" for software.
func (p Profile) Encoder() string {
	if !p.Hardware() {
		return ""
	}
	return p.codec() + "_" + string(p.Backend)
}

// Supported reports whether backend b has an encoder for codec c in this build
// of the plan (§5): AV1 has no VideoToolbox, RKMPP or V4L2 M2M encoder, and HEVC
// has none on V4L2 M2M.
func Supported(b Backend, c string) bool {
	switch b {
	case BackendVideoToolbox, BackendRKMPP:
		return c == CodecH264 || c == CodecHEVC
	case BackendV4L2M2M:
		return c == CodecH264
	case BackendQSV, BackendVAAPI, BackendNVENC, BackendAMF:
		return c == CodecH264 || c == CodecHEVC || c == CodecAV1
	}
	return false
}

// defaultQ is each backend's constant-quality value until M3 calibrates it. The
// VideoToolbox value is measured (60 gave 0.92 Mbps, VMAF 82.2 on the reference
// clip); the others are the encoders' documented mid values and are
// uncalibrated (plan §6.3).
func defaultQ(b Backend) int {
	switch b {
	case BackendVideoToolbox:
		return 65 // real-film VMAF (plan §3.1 M6): 60 missed HG8 on animation
	case BackendNVENC, BackendQSV, BackendVAAPI:
		return 23
	case BackendAMF:
		return 23
	}
	return 0
}

// Known reports whether b has an encoder profile in this build.
func Known(b Backend) bool {
	if b == BackendSoftware {
		return true
	}
	for _, k := range Backends {
		if k == b {
			return true
		}
	}
	return false
}

// initArgs is the device setup that goes before -i (plan §6.1 piece 1).
func (p Profile) initArgs() []string {
	dev := p.Device
	switch p.Backend {
	case BackendVideoToolbox:
		if p.Full {
			return []string{"-hwaccel", "videotoolbox", "-hwaccel_output_format", "videotoolbox_vld"}
		}
	case BackendVAAPI:
		if dev == "" {
			dev = "/dev/dri/renderD128"
		}
		return []string{"-init_hw_device", "vaapi=hw:" + dev, "-filter_hw_device", "hw"}
	case BackendQSV:
		if p.Windows {
			return []string{"-init_hw_device", "d3d11va=d3d", "-init_hw_device", "qsv=hw@d3d", "-filter_hw_device", "hw"}
		}
		if dev == "" {
			dev = "/dev/dri/renderD128"
		}
		return []string{"-init_hw_device", "vaapi=va:" + dev, "-init_hw_device", "qsv=hw@va", "-filter_hw_device", "hw"}
	}
	return nil
}

// pixelFilter is the last software filter: the pixel format the encoder takes,
// then the upload to the device where the encoder needs frames on it (plan §6.4
// upload mode). NVENC, AMF and the rest take system-memory frames.
func (p Profile) pixelFilter() string {
	if p.Full && p.Backend == BackendVideoToolbox {
		return "" // frames stay on the device; scale_vt is the whole chain
	}
	switch p.Backend {
	case BackendVAAPI:
		return "format=nv12,hwupload"
	case BackendQSV:
		return "format=nv12,hwupload=extra_hw_frames=64"
	}
	return "format=yuv420p"
}

// encoderArgs is the encoder and keyframe part of the argv (plan §6.1 pieces 4
// and 5). The software form is the pre-B8 argv exactly.
func (p Profile) encoderArgs(j Job, level string, bitrate uint64, seg string) []string {
	force := "expr:gte(t,n_forced*" + seg + ")"
	if !p.Hardware() {
		return []string{
			"-c:v", "libx264", "-preset", j.Preset, "-profile:v", "high", "-level:v", level,
			"-crf", crf,
			"-maxrate", strconv.FormatUint(bitrate, 10),
			"-bufsize", strconv.FormatUint(2*bitrate, 10),
			"-sc_threshold", "0",
			"-force_key_frames", force}
	}
	q := p.Q
	if q == 0 {
		q = defaultQ(p.Backend)
	}
	qs := strconv.Itoa(q)
	rate := strconv.FormatUint(bitrate, 10)
	buf := strconv.FormatUint(2*bitrate, 10)
	hevc := p.codec() == CodecHEVC
	args := []string{"-c:v", p.Encoder()}
	// Profile and level apply to H.264 only; the HEVC and AV1 encoders pick
	// theirs. NVENC takes no -level: it can make NVENC fail (plan §6.3).
	if p.codec() == CodecH264 {
		args = append(args, "-profile:v", "high")
		if p.Backend != BackendNVENC {
			args = append(args, "-level:v", level)
		}
	}
	// Rate control (plan §6.3).
	switch p.Backend {
	case BackendVideoToolbox:
		args = append(args, "-q:v", qs, "-allow_sw", "0")
	case BackendNVENC:
		args = append(args, "-rc", "vbr", "-cq", qs, "-b:v", "0", "-maxrate", rate, "-bufsize", buf, "-forced-idr", "1")
	case BackendQSV:
		args = append(args, "-global_quality", qs, "-maxrate", rate, "-bufsize", buf, "-forced_idr", "1")
	case BackendVAAPI:
		if p.AMD {
			args = append(args, "-rc_mode", "VBR", "-b:v", rate, "-maxrate", rate)
		} else {
			args = append(args, "-rc_mode", "CQP", "-global_quality", qs)
		}
	case BackendAMF:
		args = append(args, "-rc", "qvbr", "-qvbr_quality_level", qs, "-maxrate", rate)
	case BackendRKMPP, BackendV4L2M2M:
		args = append(args, "-b:v", rate, "-maxrate", rate, "-bufsize", buf)
	}
	// No B-frames keeps DTS equal to PTS, the condition of the D4 splice
	// measurement (plan §6.2). Not every encoder has the option.
	switch p.Backend {
	case BackendVideoToolbox, BackendNVENC, BackendQSV, BackendVAAPI, BackendAMF:
		args = append(args, "-bf", "0")
	}
	if hevc && (p.Backend == BackendVideoToolbox || p.Backend == BackendQSV || p.Backend == BackendVAAPI ||
		p.Backend == BackendNVENC || p.Backend == BackendAMF) {
		args = append(args, "-tag:v", "hvc1")
	}
	// Strategy F (plan §6.2): forced keyframes plus a GOP too long to trigger.
	return append(args, "-g", "100000", "-force_key_frames", force)
}

// ProbeJob is a short encode used to test a backend (plan §7.2): a generated
// 1080p source, the profile's own encoder and keyframe flags, and the same
// output offset and segment length as a real run, written to files in OutDir.
type ProbeJob struct {
	FFmpeg    string
	SegmentMS uint64
	Segments  int // how many segments to produce
	Encoder   Profile
	OutDir    string
}

// ProbeArgs builds the argv of a ProbeJob. Segments are seg-<k>.ts in OutDir.
func ProbeArgs(p ProbeJob) []string {
	p.Encoder.Full = false // the probe feeds software frames
	seg := secs(p.SegmentMS)
	total := secs(p.SegmentMS * uint64(p.Segments))
	_, h := spec.OutputSize(1920, 1080, 1080)
	argv := []string{p.FFmpeg, "-hide_banner", "-nostdin", "-loglevel", "error", "-y"}
	argv = append(argv, p.Encoder.initArgs()...)
	argv = append(argv, "-f", "lavfi", "-i", "testsrc2=size=1920x1080:rate=25",
		"-t", total, "-vf", p.Encoder.pixelFilter(), "-an")
	argv = append(argv, p.Encoder.encoderArgs(Job{Preset: "veryfast"}, spec.Level(h),
		spec.DefaultBitrate(h), seg)...)
	return append(argv,
		"-output_ts_offset", secs(spec.BaseOffsetMS),
		"-muxdelay", "0", "-muxpreload", "0",
		"-f", "hls", "-hls_time", seg, "-hls_list_size", "0", "-hls_segment_type", "mpegts",
		"-hls_segment_filename", p.OutDir+"/seg-%d.ts", p.OutDir+"/probe.m3u8")
}
