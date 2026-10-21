// Container selection for HLS: which muxer (MPEG-TS or fMP4) serves a set.
//
// Port of ngx_http_vod_hls_get_container_format
// (reference/nginx-vod-module/ngx_http_vod_hls.c:78-97).
package hls

import (
	"github.com/kownip/vod/internal/media"
)

// SelectContainer ports ngx_http_vod_hls_get_container_format
// (reference/nginx-vod-module/ngx_http_vod_hls.c:78-97).
//
// The rule inspects filtered_tracks[0] only — not "any video track in the
// set": a set whose first filtered track is audio (or AVC video) selects
// MPEG-TS even if a later track is HEVC. Explicit configuration wins over
// everything. SAMPLE-AES-CENC encryption forces fMP4.
func SelectContainer(configured ContainerFormat, firstTrackMediaType media.MediaType, firstTrackCodec media.CodecID, enc EncryptionMethod) ContainerFormat {
	if configured != ContainerAuto {
		return configured
	}
	if (firstTrackMediaType == media.MediaTypeVideo && firstTrackCodec != media.CodecAVC) ||
		enc == EncSampleAESCENC {
		return ContainerFMP4
	}
	return ContainerMPEGTS
}

// SelectContainerForTracks is the caller-friendly form: it reads
// filtered_tracks[0] off the track list. An empty list selects MPEG-TS
// (the C never sees this — a set without tracks is rejected earlier — but
// a total function keeps the router from branching).
func SelectContainerForTracks(configured ContainerFormat, tracks []*Track, enc EncryptionMethod) ContainerFormat {
	if len(tracks) == 0 {
		return ContainerMPEGTS
	}
	return SelectContainer(configured, tracks[0].MediaType, tracks[0].CodecID, enc)
}
