// Package ffargs builds the ffmpeg argv for one transcode run (plan §6).
//
// Why it is pure: the argv is the contract between vod and ffmpeg, and the
// golden tests pin it without starting a process. Every argument is a separate
// element because there is no shell, and no user text reaches a filter string:
// only numbers that vod formats itself.
package ffargs

import (
	"crypto/sha256"
	"encoding/hex"
	"strconv"

	"github.com/kownip/vod/internal/transcode/spec"
)

// Job is one ffmpeg run: a stream starting at segment StartSegment, encoded to
// the output described by Spec. Track positions are ContainerIndex values (plan
// D7), not vod's per-type ordinals.
type Job struct {
	FFmpeg              string
	InputURL            string
	StartSegment        int    // K, 0-based
	SegmentMS           uint64 // D in ms
	VideoPos            int    // ContainerIndex of the video track
	AudioPos            int    // -1 = no audio
	BurnPos             int    // -1 = no burn-in
	SrcWidth, SrcHeight int
	Spec                spec.Spec
	Preset              string
	Threads             int    // 0 leaves ffmpeg's default
	OutputBase          string // "http://127.0.0.1:<port>/out/<token>", no trailing slash
	FMP4                bool   // fragmented MP4 output (hlsfmp4) instead of MPEG-TS
}

// audioBitrate is fixed in v1 (plan D6): audio is always AAC-LC stereo.
const audioBitrate = "160k"

// crf is the quality target for capped CRF (plan §6). Maxrate caps the peaks
// and CRF keeps easy content well under the cap.
const crf = "21"

// Build returns the argv for j. argv[0] is j.FFmpeg. The order matches plan §6
// exactly, because the golden tests compare it element by element.
func Build(j Job) []string {
	argv := []string{j.FFmpeg, "-hide_banner", "-nostdin", "-loglevel", "error", "-y"}
	if j.Threads > 0 {
		argv = append(argv, "-threads", strconv.Itoa(j.Threads))
	}

	// Times stay in integer milliseconds until they are printed, so the %.3f
	// form is exact.
	segMS := j.SegmentMS
	startMS := uint64(j.StartSegment) * segMS
	if j.StartSegment > 0 {
		argv = append(argv, "-ss", secs(startMS))
	}
	argv = append(argv,
		"-reconnect", "1", "-reconnect_on_network_error", "1", "-reconnect_delay_max", "5",
		"-i", j.InputURL)

	// Only the height goes into the argv. scale=-2 derives the width, and
	// spec.OutputSize computes the same width for the master's RESOLUTION.
	_, h := spec.OutputSize(j.SrcWidth, j.SrcHeight, j.Spec.MaxHeight)
	downscale := h < j.SrcHeight
	scale := "scale=w=-2:h=" + strconv.Itoa(h) + ":flags=bicubic"
	burn := j.BurnPos >= 0

	if burn {
		fc := "[0:" + strconv.Itoa(j.VideoPos) + "][0:" + strconv.Itoa(j.BurnPos) + "]overlay=eof_action=pass[ov];"
		if downscale {
			fc += "[ov]" + scale + ",format=yuv420p[v]"
		} else {
			fc += "[ov]format=yuv420p[v]"
		}
		argv = append(argv, "-filter_complex", fc, "-map", "[v]")
	} else {
		vf := "format=yuv420p"
		if downscale {
			vf = scale + "," + vf
		}
		argv = append(argv, "-map", "0:"+strconv.Itoa(j.VideoPos), "-vf", vf)
	}

	audio := j.AudioPos >= 0
	if audio {
		argv = append(argv, "-map", "0:"+strconv.Itoa(j.AudioPos))
	}

	bitrate := j.Spec.MaxBitrateBPS
	if bitrate == 0 {
		bitrate = spec.DefaultBitrate(h)
	}
	seg := secs(segMS)
	argv = append(argv,
		"-c:v", "libx264", "-preset", j.Preset, "-profile:v", "high", "-level:v", spec.Level(h),
		"-crf", crf,
		"-maxrate", strconv.FormatUint(bitrate, 10),
		"-bufsize", strconv.FormatUint(2*bitrate, 10),
		"-sc_threshold", "0",
		"-force_key_frames", "expr:gte(t,n_forced*"+seg+")")

	if audio {
		argv = append(argv, "-c:a", "aac", "-ac", "2", "-b:a", audioBitrate)
	}

	// The base offset keeps DTS non-negative and makes a run restarted at K
	// splice with one started at 0 (plan D4).
	argv = append(argv,
		"-output_ts_offset", secs(startMS+spec.BaseOffsetMS),
		"-muxdelay", "0", "-muxpreload", "0",
		"-f", "hls", "-hls_time", seg, "-hls_list_size", "0", "-hls_playlist_type", "event")

	// The fMP4 muxer flags are the measured condition for a splice-safe init
	// (plan T10): without them the mov muxer rebases every run to tfdt 0 and
	// writes the +10 s offset into an edit list of the init, so init.mp4 would
	// differ per start segment. With them the init is byte-identical for every
	// K and the track time base is absolute.
	ext := ".ts"
	if j.FMP4 {
		argv = append(argv,
			"-hls_segment_type", "fmp4",
			"-hls_fmp4_init_filename", "init.mp4",
			"-hls_segment_options", "movflags=+frag_discont+negative_cts_offsets")
		ext = ".m4s"
	} else {
		argv = append(argv, "-hls_segment_type", "mpegts")
	}

	argv = append(argv,
		"-method", "PUT", "-http_persistent", "1",
		"-start_number", strconv.Itoa(j.StartSegment),
		"-hls_segment_filename", j.OutputBase+"/seg-%d"+ext,
		j.OutputBase+"/ffmpeg.m3u8")
	return argv
}

// Fingerprint names the encoder settings that decide the fMP4 init segment: the
// SHA-256 of the argv with everything that does not change the init held
// constant. It is the same for every start segment and every run of one stream,
// and changes when the preset, the spec, the geometry, the tracks or the
// container change (plan T10).
func Fingerprint(j Job) string {
	j.StartSegment = 0
	j.InputURL = "in"
	j.OutputBase = "out"
	j.FFmpeg = "ffmpeg"
	h := sha256.New()
	for _, a := range Build(j) {
		// NUL cannot occur in an element ("in", "out", numbers, fixed flags), so
		// the separator keeps two different argvs from hashing alike.
		h.Write([]byte(a))
		h.Write([]byte{0})
	}
	return hex.EncodeToString(h.Sum(nil))
}

// secs formats ms milliseconds as seconds with exactly three decimals, which is
// what ffmpeg's time options take in plan §6.
func secs(ms uint64) string {
	return strconv.FormatUint(ms/1000, 10) + "." + pad3(ms%1000)
}

func pad3(v uint64) string {
	s := strconv.FormatUint(v, 10)
	for len(s) < 3 {
		s = "0" + s
	}
	return s
}
