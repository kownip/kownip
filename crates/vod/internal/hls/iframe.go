// HLS iframe (keyframe-only) playlist: per-keyframe EXTINF + BYTERANGE
// entries with relative segment URIs.
//
// Port of m3u8_builder_build_iframe_playlist
// (reference/nginx-vod-module/vod/hls/m3u8_builder.c:223-340) with
// m3u8_builder_append_iframe_string (:144-157) and the header format
// (iframes_m3u8_header_format, vod/hls/m3u8_builder.h:12). The per-keyframe
// (offset, size) spans come from the TS simulation pass
// (hls_muxer_simulate_get_iframes); this file only renders them.
package hls

import (
	"strconv"
)

// IframeEntry is one keyframe row: the 0-based segment holding it, its
// EXTINF duration in ms, and its byte span inside that segment.
type IframeEntry struct {
	SegmentIndex uint32
	DurationMs   uint32
	Offset       uint64
	Size         uint64
}

// IframeParams are the inputs to BuildIframePlaylist.
type IframeParams struct {
	Conf *Config
	// TargetDuration is ceil(max_segment_duration/1000)
	// (m3u8_builder_init_config, vod/hls/m3u8_builder.c:1551).
	TargetDuration uint32
	Tracks         []*Track
	MultiSeq       bool // has_multi_sequences (single-clip sets: false)
	Entries        []IframeEntry
}

// BuildIframePlaylist ports m3u8_builder_build_iframe_playlist
// (vod/hls/m3u8_builder.c:223-340). Entry order per keyframe is EXTINF,
// BYTERANGE, segment name (m3u8_builder_append_iframe_string, :144-157);
// the segment URIs are relative (the reference passes an empty base_url
// unless absolute_iframe_urls is configured) and ENDLIST always closes.
func BuildIframePlaylist(p *IframeParams) ([]byte, error) {
	var out []byte
	out = append(out, "#EXTM3U\n#EXT-X-TARGETDURATION:"...)
	out = strconv.AppendUint(out, uint64(p.TargetDuration), 10)
	out = append(out, "\n#EXT-X-VERSION:4\n#EXT-X-MEDIA-SEQUENCE:1\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-I-FRAMES-ONLY\n"...)
	suffix := TracksSpec(p.Tracks, p.MultiSeq) + ".ts\n"
	for i := range p.Entries {
		e := &p.Entries[i]
		out = appendExtinf(out, uint64(e.DurationMs), 1000)
		// Port of byte_range_tag_format "#EXT-X-BYTERANGE:%uD@%uD\n"
		// (vod/hls/m3u8_builder.c:43): size first, then offset.
		out = append(out, "#EXT-X-BYTERANGE:"...)
		out = strconv.AppendUint(out, e.Size, 10)
		out = append(out, '@')
		out = strconv.AppendUint(out, e.Offset, 10)
		out = append(out, '\n')
		out = AppendSegmentName(out, "", p.Conf.SegmentPrefix, e.SegmentIndex, suffix)
	}
	out = append(out, "#EXT-X-ENDLIST\n"...)
	return out, nil
}
