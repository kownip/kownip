// Static HLS request descriptors: the filename-prefix table that binds a
// request kind to (track-selection flags, parse flags, class, codecs,
// timescale). Handlers are deliberately absent — InitFrames needs the TS
// muxer (W11) and the fMP4 fragmenter (W4), HandleMeta needs this package's
// builders wired to a media set (T8). T8 consumes this table when porting
// ngx_http_vod_hls_parse_uri_file_name.
//
// Source: the hls_*_request table
// (reference/nginx-vod-module/ngx_http_vod_hls.c:1006-1104).
package hls

import (
	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/media"
)

// Descriptor is the handler-free half of httpx.RequestDesc.
type Descriptor struct {
	Flags      uint32 // REQUEST_FLAG_* (vod/media_format.h:77-83)
	ParseType  uint32 // PARSE_FLAG_* (vod/media_format.h:46-74)
	Class      httpx.RequestClass
	CodecsMask uint64
	Timescale  uint32
}

// ToRequestDesc lifts a Descriptor into an httpx.RequestDesc with the given
// handlers attached.
func (d Descriptor) ToRequestDesc(handleMeta func(*httpx.Ctx) (httpx.MetaResponse, error)) httpx.RequestDesc {
	return httpx.RequestDesc{
		Flags:      d.Flags,
		ParseType:  d.ParseType,
		Class:      d.Class,
		CodecsMask: d.CodecsMask,
		Timescale:  d.Timescale,
		HandleMeta: handleMeta,
	}
}

var (
	// MasterRequest ports hls_master_request (ngx_http_vod_hls.c:1006).
	MasterRequest = Descriptor{
		Flags:      0,
		ParseType:  media.ParseFlagDurationLimitsAndTotalSize | media.ParseFlagKeyFrameBitrate | media.ParseFlagCodecName | media.ParseFlagParsedExtraDataSize | media.ParseFlagCodecTransferChr,
		Class:      httpx.ClassOther,
		CodecsMask: SupportedCodecs | media.CodecFlag(media.CodecWebVTT),
		Timescale:  media.HLSTimescale,
	}

	// IndexRequest ports hls_index_request (ngx_http_vod_hls.c:1016).
	IndexRequest = Descriptor{
		Flags:      httpx.ReqFlagSingleTrackPerMediaType | httpx.ReqFlagTimeDependentOnLive,
		ParseType:  media.ParseBasicMetadataOnly,
		Class:      httpx.ClassManifest,
		CodecsMask: SupportedCodecs | media.CodecFlag(media.CodecWebVTT),
		Timescale:  media.HLSTimescale,
	}

	// IframesRequest ports hls_iframes_request (ngx_http_vod_hls.c:1026).
	IframesRequest = Descriptor{
		Flags:      httpx.ReqFlagSingleTrackPerMediaType | httpx.ReqFlagParseAllClips,
		ParseType:  media.ParseFlagFramesAllExceptOffsets | media.ParseFlagParsedExtraDataSize,
		Class:      httpx.ClassOther,
		CodecsMask: SupportedCodecsTS,
		Timescale:  media.HLSTimescale,
	}

	// EncKeyRequest ports hls_enc_key_request (ngx_http_vod_hls.c:1036).
	EncKeyRequest = Descriptor{
		Flags:      httpx.ReqFlagSingleTrackPerMediaType,
		ParseType:  media.ParseBasicMetadataOnly,
		Class:      httpx.ClassOther,
		CodecsMask: SupportedCodecs,
		Timescale:  media.HLSTimescale,
	}

	// TSSegmentRequest ports hls_ts_segment_request (ngx_http_vod_hls.c:1046).
	TSSegmentRequest = Descriptor{
		Flags:      httpx.ReqFlagSingleTrackPerMediaType,
		ParseType:  media.ParseFlagFramesAll | media.ParseFlagParsedExtraData | media.ParseFlagInitialPTSDelay,
		Class:      httpx.ClassSegment,
		CodecsMask: SupportedCodecsTS,
		Timescale:  media.HLSTimescale,
	}

	// FMP4SegmentRequest ports hls_mp4_segment_request (ngx_http_vod_hls.c:1056).
	FMP4SegmentRequest = Descriptor{
		Flags:      httpx.ReqFlagSingleTrackPerMediaType,
		ParseType:  media.ParseFlagFramesAll | media.ParseFlagInitialPTSDelay,
		Class:      httpx.ClassSegment,
		CodecsMask: SupportedCodecsMP4,
		Timescale:  media.HLSTimescale,
	}

	// VTTSegmentRequest ports hls_vtt_segment_request (ngx_http_vod_hls.c:1086).
	VTTSegmentRequest = Descriptor{
		Flags:      httpx.ReqFlagSingleTrack,
		ParseType:  media.ParseFlagFramesAll | media.ParseFlagExtraData,
		Class:      httpx.ClassSegment,
		CodecsMask: media.CodecFlag(media.CodecWebVTT),
		Timescale:  WebVTTTimescale,
	}

	// FMP4InitRequest ports hls_mp4_init_request (ngx_http_vod_hls.c:1096).
	FMP4InitRequest = Descriptor{
		Flags:      httpx.ReqFlagSingleTrackPerMediaType,
		ParseType:  media.ParseBasicMetadataOnly | media.ParseFlagSaveRawAtoms,
		Class:      httpx.ClassOther,
		CodecsMask: SupportedCodecsMP4,
		Timescale:  media.HLSTimescale,
	}
)
