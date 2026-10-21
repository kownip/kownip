// Package hls ports the HLS manifest layer of the reference: the m3u8
// builders (vod/hls/m3u8_builder.c), the container-selection rule
// (ngx_http_vod_hls.c:78-97) and the URL naming helpers
// (manifest_utils_append_tracks_spec in vod/manifest_utils.c,
// m3u8_builder_append_segment_name in vod/hls/m3u8_builder.c).
//
// What this package does NOT do (later workstreams): MPEG-TS muxing
// (hls_muxer.c, W11), the I-frame playlist byte ranges
// (m3u8_builder_build_iframe_playlist needs the TS simulation, W11),
// fMP4 init/fragment bytes (internal/mp4 writer, W4), WebVTT segment bytes
// (T9), encryption (M4), and HTTP serving (T8).
//
// The renderers take plain inputs (tracks, segment durations) and return
// bytes, so they are testable without a server: the gate compares rendered
// bytes against the live reference (see golden_test.go).
package hls

import (
	"github.com/kownip/vod/internal/media"
)

// ContainerFormat ports the HLS_CONTAINER_* enum (vod/hls/m3u8_builder.h:15-19).
type ContainerFormat uint32

const (
	ContainerAuto   ContainerFormat = iota // HLS_CONTAINER_AUTO
	ContainerMPEGTS                        // HLS_CONTAINER_MPEGTS
	ContainerFMP4                          // HLS_CONTAINER_FMP4
)

// EncryptionMethod ports hls_encryption_type_t
// (vod/hls/hls_encryption.h:10-13). Only None is supported by this package;
// the rest are recognised so callers fail closed instead of silently
// emitting a clear playlist.
type EncryptionMethod uint32

const (
	EncNone EncryptionMethod = iota
	EncAES128
	EncSampleAES
	EncSampleAESCENC
)

// Content types emitted with HLS responses. Sources: m3u8_content_type,
// mpeg_ts_content_type, vtt_content_type (ngx_http_vod_hls.c:47-50),
// mp4_video/audio_content_type (vod/mp4/mp4_fragment.c:5-6),
// encryption_key_content_type (ngx_http_vod_hls.c:48).
const (
	ContentTypeM3U8     = "application/vnd.apple.mpegurl"
	ContentTypeTS       = "video/MP2T"
	ContentTypeVTT      = "text/vtt"
	ContentTypeMP4Video = "video/mp4"
	ContentTypeMP4Audio = "audio/mp4"
	ContentTypeKey      = "application/octet-stream"
)

// FragmentContentType ports mp4_fragment_get_content_type
// (vod/mp4/mp4_fragment.c:416): video/mp4 when the set has a video track,
// audio/mp4 otherwise.
func FragmentContentType(videoTrackCount uint32) string {
	if videoTrackCount > 0 {
		return ContentTypeMP4Video
	}
	return ContentTypeMP4Audio
}

// Supported codec masks. Sources: SUPPORTED_CODECS_MP4 / SUPPORTED_CODECS_TS
// (ngx_http_vod_hls.c:19-37). The Go CodecID order matches the C
// VOD_CODEC_ID_* order (internal/media), so CodecFlag math is identical.
var (
	SupportedCodecsMP4 = media.CodecFlag(media.CodecAVC) |
		media.CodecFlag(media.CodecHEVC) |
		media.CodecFlag(media.CodecAV1) |
		media.CodecFlag(media.CodecAAC) |
		media.CodecFlag(media.CodecAC3) |
		media.CodecFlag(media.CodecEAC3) |
		media.CodecFlag(media.CodecMP3) |
		media.CodecFlag(media.CodecDTS) |
		media.CodecFlag(media.CodecFLAC)

	SupportedCodecsTS = media.CodecFlag(media.CodecAVC) |
		media.CodecFlag(media.CodecHEVC) |
		media.CodecFlag(media.CodecAAC) |
		media.CodecFlag(media.CodecAC3) |
		media.CodecFlag(media.CodecEAC3) |
		media.CodecFlag(media.CodecMP3) |
		media.CodecFlag(media.CodecDTS)

	SupportedCodecs = SupportedCodecsMP4 | SupportedCodecsTS
)

// WebVTTTimescale ports WEBVTT_TIMESCALE
// (vod/subtitle/webvtt_builder.h:8).
const WebVTTTimescale = 1000

// Config ports the fields of m3u8_config_t this package reads
// (vod/hls/m3u8_builder.h:21-35). Defaults are the merged nginx defaults
// (ngx_http_vod_hls.c:1138-1142, 1152).
type Config struct {
	// M3U8Version is conf->m3u8_version: 3 by default, 5 when encryption or
	// key formats are configured (m3u8_builder_init_config,
	// vod/hls/m3u8_builder.c:1533). The index builder overrides it to 6 for
	// fMP4; the scale for EXTINF/TARGETDURATION always comes from this
	// field (m3u8_builder.c:564).
	M3U8Version int
	// Container is conf->container_format (default auto).
	Container ContainerFormat
	// ForceUnmuxed is conf->force_unmuxed_segments (default false).
	ForceUnmuxed bool
	// OutputIframesPlaylist is conf->output_iframes_playlist (default true).
	OutputIframesPlaylist bool
	// File name prefixes (defaults "index", "iframes", "seg", "init").
	IndexPrefix   string
	IframesPrefix string
	SegmentPrefix string
	InitPrefix    string
}

// DefaultConfig returns the reference's merged defaults for a clear (no
// encryption) location: version 3, auto container, iframes on.
func DefaultConfig() *Config {
	return &Config{
		M3U8Version:           3,
		Container:             ContainerAuto,
		ForceUnmuxed:          false,
		OutputIframesPlaylist: true,
		IndexPrefix:           "index",
		IframesPrefix:         "iframes",
		SegmentPrefix:         "seg",
		InitPrefix:            "init",
	}
}

// InitConfig ports m3u8_builder_init_config (vod/hls/m3u8_builder.c:1533):
// version 5 when sample-aes(-cenc) encryption or key formats are configured,
// else 3. (The iframes header it also builds belongs to the iframe playlist
// builder, which lives in W11 with the TS muxer.)
func InitConfig(conf *Config, enc EncryptionMethod, keyFormat, keyFormatVersions string) {
	if enc == EncSampleAES || enc == EncSampleAESCENC ||
		keyFormat != "" || keyFormatVersions != "" {
		conf.M3U8Version = 5
	} else {
		conf.M3U8Version = 3
	}
}
