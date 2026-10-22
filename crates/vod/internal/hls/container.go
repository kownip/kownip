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

// SelectContainerForTracks is the caller-friendly form: the AUTO decision
// starts from filtered_tracks[0] (the C reads only that one) and then scans
// the rest of the set for a codec the MPEG-TS muxer cannot carry. The C only
// inspects the first track, which is why a FLAC audio track behind an AVC
// video track used to select TS and be silently dropped from the .ts
// segments (backlog G1). An audio-first FLAC set has the same problem, so the
// scan is over every track, not just the video ones.
//
// A configured container still wins: only AUTO is adjusted. An empty list
// selects MPEG-TS (the C never sees this — a set without tracks is rejected
// earlier — but a total function keeps the router from branching).
func SelectContainerForTracks(configured ContainerFormat, tracks []*Track, enc EncryptionMethod) ContainerFormat {
	if len(tracks) == 0 {
		return ContainerMPEGTS
	}
	container := SelectContainer(configured, tracks[0].MediaType, tracks[0].CodecID, enc)
	if container != ContainerMPEGTS || configured != ContainerAuto {
		return container
	}
	for _, t := range tracks {
		// Subtitles are side files and never muxed into the segment
		// container, so they do not constrain it.
		if t.MediaType != media.MediaTypeVideo && t.MediaType != media.MediaTypeAudio {
			continue
		}
		if !media.CodecInMask(t.CodecID, SupportedCodecsTS) {
			return ContainerFMP4
		}
	}
	return container
}
