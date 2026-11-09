package ffargs

import (
	"crypto/sha256"
	"encoding/hex"
	"strconv"

	"github.com/kownip/vod/internal/transcode/spec"
)

// AudioJob is one ffmpeg run that converts a single audio track to an fMP4 HLS
// audio rendition (backlog B7). The video is not touched here: it is served by
// the remux path, so this run has no video, no filters and no burn-in.
//
// The segment grid is fixed from time zero (SegmentMS), not taken from the
// video's keyframes. HLS renditions are independent playlists, so the audio
// segments need not line up with the video's, and a run restarted at segment K
// lands on the same grid as one started at 0.
type AudioJob struct {
	FFmpeg       string
	InputURL     string
	StartSegment int    // K, 0-based
	SegmentMS    uint64 // D in ms
	AudioPos     int    // ContainerIndex of the audio track
	Spec         spec.AudioSpec
	Threads      int    // 0 leaves ffmpeg's default
	OutputBase   string // "http://127.0.0.1:<port>/out/<token>", no trailing slash
}

// BuildAudio returns the argv for j. argv[0] is j.FFmpeg. Like Build it is pure,
// every argument is its own element, and only numbers vod formats itself reach
// the command line.
//
// The output timestamps are the source's own (-ss and -output_ts_offset use the
// same start), because the remuxed video keeps the source timeline; Build adds a
// base offset instead because there both tracks are re-timed together.
func BuildAudio(j AudioJob) []string {
	argv := []string{j.FFmpeg, "-hide_banner", "-nostdin", "-loglevel", "error", "-y"}
	if j.Threads > 0 {
		argv = append(argv, "-threads", strconv.Itoa(j.Threads))
	}

	startMS := uint64(j.StartSegment) * j.SegmentMS
	if j.StartSegment > 0 {
		argv = append(argv, "-ss", secs(startMS))
	}
	argv = append(argv,
		"-reconnect", "1", "-reconnect_on_network_error", "1", "-reconnect_delay_max", "5",
		"-i", j.InputURL,
		"-map", "0:"+strconv.Itoa(j.AudioPos),
		"-vn", "-sn", "-dn",
		"-c:a", j.Spec.Codec, "-ac", strconv.Itoa(j.Spec.Channels),
		"-b:a", strconv.FormatUint(j.Spec.BitrateBPS, 10),
		"-output_ts_offset", secs(startMS),
		"-f", "hls", "-hls_time", secs(j.SegmentMS), "-hls_list_size", "0", "-hls_playlist_type", "event",
		// The same fMP4 flags as the video path, for the same reason: they make
		// init.mp4 identical for every start segment.
		"-hls_segment_type", "fmp4",
		"-hls_fmp4_init_filename", "init.mp4",
		"-hls_segment_options", "movflags=+frag_discont+negative_cts_offsets",
		"-method", "PUT", "-http_persistent", "1",
		"-start_number", strconv.Itoa(j.StartSegment),
		"-hls_segment_filename", j.OutputBase+"/seg-%d.m4s",
		j.OutputBase+"/ffmpeg.m3u8")
	return argv
}

// FingerprintAudio is Fingerprint for an audio run: the SHA-256 of the argv with
// the start segment, the URLs and the binary path held constant, so it names
// the settings that decide the init segment and nothing else.
func FingerprintAudio(j AudioJob) string {
	j.StartSegment = 0
	j.InputURL = "in"
	j.OutputBase = "out"
	j.FFmpeg = "ffmpeg"
	h := sha256.New()
	for _, a := range BuildAudio(j) {
		h.Write([]byte(a))
		h.Write([]byte{0})
	}
	return hex.EncodeToString(h.Sum(nil))
}
