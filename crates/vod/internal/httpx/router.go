// Router: URI -> (file, request descriptor, parsed filename tokens).
//
// Ports ngx_http_vod_hls_parse_uri_file_name
// (reference/nginx-vod-module/ngx_http_vod_hls.c:1205),
// ngx_http_vod_dash_parse_uri_file_name (ngx_http_vod_dash.c:576) and the
// shared tokenizer ngx_http_vod_parse_uri_file_name
// (ngx_http_vod_request_parse.c:209), including the track-token helper
// ngx_http_vod_extract_track_tokens (:139).
//
// URL shape (stage 2b: three segments, no mount prefix; the media server
// mounts the handler wherever it likes, cmd/vod keeps the legacy paths via a
// shim):
//
//	/hls/<id>/index-v1-a1.m3u8      HLS media playlist (fMP4 on this server)
//	/hls/<id>/master.m3u8           HLS master playlist
//	/hls/<id>/seg-1-v1-a1.m4s       HLS fMP4 segment
//	/hls/<id>/init-v1-a1.mp4        HLS fMP4 init segment
//	/hlsfmp4/<id>/...               same set, forced fMP4
//	/dash/<id>/manifest.mpd         DASH MPD
//	/dash/<id>/fragment-1-v1-x3.m4s DASH fragment
//	/dash/<id>/init-v1-x3.mp4       DASH init segment
//	/hls/<id>/attachment-<N>        MKV attachment N (0-based), under all three prefixes
//	/hls/<id>/sub-t<N>.ass          MKV ASS/SSA track N (1-based per type), all three prefixes
//	/hls/<id>/sub-t<N>.sup          MKV PGS track N (1-based per type), all three prefixes
//
// Deviation (PLAN.md non-goal, M4/W11): the reference serves MPEG-TS on the
// /local/hls/ location for AVC sources. This server has no TS muxer yet, so
// both HLS locations serve fMP4 (EXT-X-MAP + EXT-X-VERSION:6 + .m4s), which
// keeps every emitted manifest grammar-consistent (verify_grammar.py MAP<=>fMP4
// rule). A seg-*.ts request parses successfully but gets 501 until W11 lands.
package httpx

import (
	"errors"
	"fmt"
	"net/http"
	"net/url"
	"strconv"
	"strings"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/transcode/spec"
	"github.com/kownip/vod/internal/verr"
)

// Proto selects the location family, mirroring the three nginx locations in
// tests/reference/nginx.conf.
type Proto int

const (
	ProtoHLS Proto = iota
	ProtoHLSFMP4
	ProtoDASH
)

// Kind identifies the request descriptor selected by prefix+extension,
// porting the static hls_*_request / dash_*_request tables
// (ngx_http_vod_hls.c:1006-1104, ngx_http_vod_dash.c:460-530).
type Kind int

const (
	KindHLSMaster Kind = iota
	KindHLSIndex
	KindHLSIframes
	KindHLSTS
	KindHLSFMP4
	KindHLSInit
	KindHLSEncKey
	KindHLSVTT
	KindDASHManifest
	KindDASHInit
	KindDASHFragment
	KindDASHWebMInit
	KindDASHWebMFragment
	KindDASHVTT
	KindDASHTTML
	KindAttachment
	KindSubtitleASS
	KindSubtitlePGS
)

// Request-target filename prefixes, mirroring the merged nginx defaults
// (ngx_http_vod_hls.c merge: "master","index","iframes","seg","init";
// ngx_http_vod_dash.c merge: "manifest","init","fragment","sub").
const (
	prefixMaster   = "master"
	prefixIndex    = "index"
	prefixIframes  = "iframes"
	prefixSeg      = "seg"
	prefixInit     = "init"
	prefixManifest = "manifest"
	prefixFragment = "fragment"
	prefixSub      = "sub"
)

// StatusError carries the reference's error class as an HTTP status, porting
// the error_map in ngx_http_vod_utils.c:3-14:
//
//	VOD_BAD_DATA -> 404, VOD_BAD_REQUEST -> 400, VOD_BAD_MAPPING -> 503,
//	VOD_NO_STREAMS -> 404 (segments) / VOD_BAD_REQUEST -> 400 (manifests),
//	VOD_EXPIRED/VOD_EMPTY_MAPPING -> 404, ALLOC/UNEXPECTED/NOT_FOUND -> 500.
type StatusError struct {
	code int
	msg  string
	// err is an optional cause matched by errors.Is (stage 6 Part C): the
	// source sentinel for a missing item, or a verr sentinel for an
	// unsupported container/codec. Nil for grammar and status-only errors.
	err error
	// retryAfter is the Retry-After value in seconds for a transient failure
	// (the transcode busy and timeout answers, plan §8). Zero means no header.
	retryAfter int
}

func (e *StatusError) Error() string { return e.msg }

// StatusCode reports the HTTP status for ServeHTTP.
func (e *StatusError) StatusCode() int { return e.code }

// Unwrap exposes the typed cause, if any.
func (e *StatusError) Unwrap() error { return e.err }

// Is makes the request pipeline's errors match the public sentinels:
// every NotFound-class error is a source.ErrNotFound (and therefore
// vod.ErrNotFound), and the explicit causes match their verr sentinel.
func (e *StatusError) Is(target error) bool {
	if e.err != nil && errors.Is(e.err, target) {
		return true
	}
	return e.code == http.StatusNotFound && errors.Is(source.ErrNotFound, target)
}

func BadRequest(format string, args ...any) *StatusError {
	return &StatusError{code: http.StatusBadRequest, msg: fmt.Sprintf(format, args...)}
}

func NotFound(format string, args ...any) *StatusError {
	return &StatusError{code: http.StatusNotFound, msg: fmt.Sprintf(format, args...), err: source.ErrNotFound}
}

// unsupportedFormat reports a container the demuxers cannot identify. The
// status class stays 404 (VOD_BAD_DATA), exactly as before.
func unsupportedFormat(format string, args ...any) *StatusError {
	return &StatusError{code: http.StatusNotFound, msg: fmt.Sprintf(format, args...), err: verr.ErrUnsupportedFormat}
}

// unsupportedCodec reports tracks the request's codec mask filters out. The
// status follows the caller's class (400 for manifests, 404 for segments), and
// messages are unchanged from before the typed error existed.
func unsupportedCodec(code int, format string, args ...any) *StatusError {
	return &StatusError{code: code, msg: fmt.Sprintf(format, args...), err: verr.ErrUnsupportedCodec}
}

// UnsupportedTranscode reports a -q request the server cannot run: the engine
// has no transcode manager, or the request names an artifact v1 cannot encode.
func UnsupportedTranscode(format string, args ...any) *StatusError {
	return unsupportedFormat(format, args...)
}

// UnsupportedCodecError is unsupportedCodec for the HTTP front end: a source
// track the transcode path cannot carry (HDR video, a non-image burn
// subtitle). The status class follows the caller (404 for these routes).
func UnsupportedCodecError(code int, format string, args ...any) *StatusError {
	return unsupportedCodec(code, format, args...)
}

// Retryable reports a transient transcode failure with the Retry-After value
// plan §8 prescribes (503 for a full concurrency cap or a slow segment).
func Retryable(code, retryAfterSeconds int, format string, args ...any) *StatusError {
	return &StatusError{code: code, msg: fmt.Sprintf(format, args...), retryAfter: retryAfterSeconds}
}

// BadGateway reports a failed encoder run (plan §8: 502).
func BadGateway(format string, args ...any) *StatusError {
	return &StatusError{code: http.StatusBadGateway, msg: fmt.Sprintf(format, args...)}
}

// RetryAfter is the Retry-After value in seconds, or 0 when the response
// carries none.
func (e *StatusError) RetryAfter() int { return e.retryAfter }

// NotImplemented reports a recognised-but-unservable output (TS/W11,
// WebM/W7): the grammar is valid, the muxer does not exist yet.
func NotImplemented(format string, args ...any) *StatusError {
	return &StatusError{code: http.StatusNotImplemented, msg: fmt.Sprintf(format, args...)}
}

// RangeNotSatisfiable is the typed error a 416 response reports to the request
// hook; the body is the nginx page built by the server, not this message.
func RangeNotSatisfiable() *StatusError {
	return &StatusError{code: http.StatusRequestedRangeNotSatisfiable, msg: "requested range not satisfiable"}
}

// Unavailable reports a transient condition where retrying is the right move:
// the source object changed under the request (source.ErrChanged) and the next
// request reparses it, or the engine is closed. It maps to VOD_BAD_MAPPING's
// class (503) rather than a corrupt-file 404.
func Unavailable(format string, args ...any) *StatusError {
	return &StatusError{code: http.StatusServiceUnavailable, msg: fmt.Sprintf(format, args...)}
}

// Route is a fully parsed request: which item, which descriptor, which tokens.
type Route struct {
	Proto Proto
	ID    string // item ID, e.g. avc_aac.mp4 (one percent-decoded path segment)
	Kind  Kind
	Desc  RequestDesc // flags/parse-type/class/codecs/timescale for the pipeline
	// Params carries the tokenized filename. Track masks are per media type
	// (track_mask_t); the default selects bit 0 of every type, or every bit
	// when the descriptor allows multi streams per type
	// (ngx_http_vod_request_parse.c:232-244).
	TracksMask [media.MediaTypeCount]media.TrackMask
	// SegmentIndex is the 0-based segment number (wire is 1-based).
	SegmentIndex uint32
	// ClipIndex is the 0-based -c<N> token, or InvalidClipIndex when absent
	// (INVALID_CLIP_INDEX, vod/media_set.h:14).
	ClipIndex uint32
	// Version is the -x<N> token minus 1 (request_params_t.version).
	Version uint32
	// DefaultAudio is the -da<N> token: the 1-based per-type Number of the
	// audio track that becomes the manifest default while every track stays
	// listed. Zero means "no da token".
	DefaultAudio int
	// DefaultSubtitle is the -dt<N> token: the 1-based per-type Number of the
	// embedded subtitle track that becomes the manifest default while every
	// track stays listed (task B1b). Zero means "no dt token".
	DefaultSubtitle int
	// AttachmentIndex is the 0-based N of attachment-<N>: the position in
	// Extra.Attachments (mkv.Attachment.Index). Set for KindAttachment only.
	AttachmentIndex int
	// SubtitleIndex is the 1-based N of sub-t<N>.ass and sub-t<N>.sup: the
	// per-type subtitle number, as in the t<N> token. Set for KindSubtitleASS
	// and KindSubtitlePGS only.
	SubtitleIndex int
	// Transcode is the -q token's spec (B6, plan §5): a re-encoded stream
	// instead of a remux. Only the HLS master, media playlist and rendition
	// routes carry one, plus the segment artifact of the location's container:
	// .ts (and .vtt) on ProtoHLS, .m4s, init and .vtt on ProtoHLSFMP4 (B6c).
	// Elsewhere the token is a 404 wrapping ErrUnsupportedFormat.
	Transcode *spec.Spec
	// AudioTranscode is the -qa token's spec (backlog B7): one audio track
	// converted to fMP4 while the video and subtitles stay a remux. Only the
	// fMP4 HLS location carries one, on the master, the audio's own media
	// playlist, and its init and segments. It never clears the track masks:
	// the request names its tracks, and the video and subtitle URLs of the same
	// master carry no token at all.
	AudioTranscode *spec.AudioSpec
	// tracksExplicit reports that the request named at least one v/a/t track
	// token, which clears the descriptor's default masks. A -q request makes
	// the A/V selection explicit (plan D13), so an un-tokened request selects
	// nothing instead of falling back to "track 0 of every type".
	tracksExplicit bool
}

const invalidClipIndex = ^uint32(0)

// DASH request descriptors, porting the dash_*_request table
// (ngx_http_vod_dash.c:460-530). HLS descriptors live in internal/hls
// (requests.go); they are referenced from selectDescriptor so the grammar and
// the parse flags stay in one place.
type dashDescriptor struct {
	flags      uint32
	parseType  uint32
	class      RequestClass
	codecsMask uint64
	timescale  uint32
}

// port of dash_manifest_request (ngx_http_vod_dash.c:460)
var dashManifestDesc = dashDescriptor{
	flags:      ReqFlagTimeDependentOnLive,
	parseType:  media.ParseFlagDurationLimitsAndTotalSize | media.ParseFlagInitialPTSDelay | media.ParseFlagCodecName,
	class:      ClassManifest,
	codecsMask: dashSupportedCodecs | media.CodecFlag(media.CodecWebVTT),
	timescale:  media.DASHTimescale,
}

// port of dash_mp4_init_request (ngx_http_vod_dash.c:469)
//
// The mask carries no subtitle codec, exactly like HLS's FMP4InitRequest
// (hls_mp4_init_request) and like the reference's dash_mp4_init_request: a
// text track has no ISO sample entry, so there is no init segment to build.
// Keeping the old WebVTT flag let a side-file .vtt track through this
// descriptor and fail later in the MP4 writer with a 500 (backlog G8).
var dashInitDesc = dashDescriptor{
	flags:      ReqFlagSingleTrack,
	parseType:  media.ParseBasicMetadataOnly | media.ParseFlagSaveRawAtoms,
	class:      ClassOther,
	codecsMask: dashSupportedCodecsMP4,
	timescale:  media.DASHTimescale,
}

// port of dash_mp4_fragment_request (ngx_http_vod_dash.c:478)
var dashFragmentDesc = dashDescriptor{
	flags:      ReqFlagSingleTrack,
	parseType:  media.ParseFlagFramesAll | media.ParseFlagInitialPTSDelay,
	class:      ClassSegment,
	codecsMask: dashSupportedCodecsMP4,
	timescale:  media.DASHTimescale,
}

// port of SUPPORTED_CODECS_MP4 / SUPPORTED_CODECS_WEBM / SUPPORTED_CODECS
// (ngx_http_vod_dash.c:18-20).
//
// Deviation (backlog G2/G3, task A1): the C's DASH MP4 mask lists only
// AVC/HEVC/AAC/AC-3/E-AC-3 while its own dash_codecs[] table knows MP3, DTS
// and FLAC. The mask is what decides whether a track survives parsing, so the
// table entries were unreachable: MP3/DTS were silently dropped from every
// DASH manifest and FLAC (audio/mp4, fLaC+dfLa via the shared MP4 writer) was
// dropped too. The mask now follows codecInfoFor, which is the authority for
// what the MPD writer can address.
var (
	dashSupportedCodecsMP4 = media.CodecFlag(media.CodecAVC) |
		media.CodecFlag(media.CodecHEVC) |
		media.CodecFlag(media.CodecAAC) |
		media.CodecFlag(media.CodecAC3) |
		media.CodecFlag(media.CodecEAC3) |
		media.CodecFlag(media.CodecMP3) |
		media.CodecFlag(media.CodecDTS) |
		media.CodecFlag(media.CodecFLAC)
	dashSupportedCodecsWebM = media.CodecFlag(media.CodecVP8) |
		media.CodecFlag(media.CodecVP9) |
		media.CodecFlag(media.CodecAV1) |
		media.CodecFlag(media.CodecVorbis) |
		media.CodecFlag(media.CodecOpus)
	dashSupportedCodecs = dashSupportedCodecsMP4 | dashSupportedCodecsWebM
)

// selectDescriptor matches prefix+extension to a descriptor, porting the
// if/else chains in ngx_http_vod_hls_parse_uri_file_name and
// ngx_http_vod_dash_parse_uri_file_name. It returns the kind, the filename
// remainder to tokenize, and the filename flags for the tokenizer
// (PARSE_FILE_NAME_*).
func selectDescriptor(proto Proto, fileName string) (Kind, string, uint32, RequestDesc, error) {
	switch proto {
	case ProtoHLS, ProtoHLSFMP4:
		return selectHLSDescriptor(fileName)
	case ProtoDASH:
		return selectDASHDescriptor(fileName)
	}
	return 0, "", 0, RequestDesc{}, NotFound("unknown protocol")
}

// hlsDesc adapts an internal/hls Descriptor (which carries no handlers) into
// the httpx RequestDesc the pipeline consumes.
func hlsDesc(flags, parseType uint32, class RequestClass, codecsMask uint64, timescale uint32) RequestDesc {
	return RequestDesc{
		Flags: flags, ParseType: parseType, Class: class,
		CodecsMask: codecsMask, Timescale: timescale,
	}
}

// selectHLSDescriptor ports ngx_http_vod_hls_parse_uri_file_name
// (ngx_http_vod_hls.c:1205-1330). Prefix table (in C order): seg+.ts,
// seg+.m4s, seg+.vtt, *.m3u8 (index|iframes|master), encryption+.key,
// init+.mp4. Anything else is VOD_BAD_REQUEST ("unidentified request").
func selectHLSDescriptor(fileName string) (Kind, string, uint32, RequestDesc, error) {
	const (
		expectSegment = uint32(0x1) // PARSE_FILE_NAME_EXPECT_SEGMENT_INDEX
		multiStreams  = uint32(0x2) // PARSE_FILE_NAME_MULTI_STREAMS_PER_TYPE
		allowClip     = uint32(0x4) // PARSE_FILE_NAME_ALLOW_CLIP_INDEX
	)
	// Import cycle note: internal/hls imports internal/httpx, so the HLS
	// descriptor constants cannot be imported here. The flag/parse/class/
	// mask values below are transcribed from the same table
	// (ngx_http_vod_hls.c:1006-1104, mirrored in internal/hls/requests.go);
	// hls/requests.go is the canonical Go copy and these must match it.
	if rest, ok := matchPrefixPostfix(fileName, prefixSeg, ".ts"); ok {
		return KindHLSTS, rest, expectSegment, hlsDesc(
			ReqFlagSingleTrackPerMediaType,
			media.ParseFlagFramesAll|media.ParseFlagParsedExtraData|media.ParseFlagInitialPTSDelay,
			ClassSegment, hlsSupportedCodecsTS, media.HLSTimescale), nil
	}
	if rest, ok := matchPrefixPostfix(fileName, prefixSeg, ".m4s"); ok {
		return KindHLSFMP4, rest, expectSegment, hlsDesc(
			ReqFlagSingleTrackPerMediaType,
			media.ParseFlagFramesAll|media.ParseFlagInitialPTSDelay,
			ClassSegment, hlsSupportedCodecsMP4, media.HLSTimescale), nil
	}
	if rest, ok := matchPrefixPostfix(fileName, prefixSeg, ".vtt"); ok {
		return KindHLSVTT, rest, expectSegment, hlsDesc(
			ReqFlagSingleTrack,
			media.ParseFlagFramesAll|media.ParseFlagExtraData,
			ClassSegment, media.CodecFlag(media.CodecWebVTT), webVTTTimescale), nil
	}
	if strings.HasSuffix(fileName, ".m3u8") {
		trimmed := fileName[:len(fileName)-len(".m3u8")]
		if rest, ok := cutPrefix(trimmed, prefixIndex); ok {
			return KindHLSIndex, rest, 0, hlsDesc(
				ReqFlagSingleTrackPerMediaType|ReqFlagTimeDependentOnLive,
				media.ParseBasicMetadataOnly,
				ClassManifest, hlsSupportedCodecs|media.CodecFlag(media.CodecWebVTT), media.HLSTimescale), nil
		}
		if rest, ok := cutPrefix(trimmed, prefixIframes); ok {
			return KindHLSIframes, rest, 0, hlsDesc(
				ReqFlagSingleTrackPerMediaType|ReqFlagParseAllClips,
				media.ParseFlagFramesAllExceptOffsets|media.ParseFlagParsedExtraDataSize,
				ClassOther, hlsSupportedCodecsTS, media.HLSTimescale), nil
		}
		if rest, ok := cutPrefix(trimmed, prefixMaster); ok {
			return KindHLSMaster, rest, multiStreams, hlsDesc(
				0,
				media.ParseFlagDurationLimitsAndTotalSize|media.ParseFlagKeyFrameBitrate|media.ParseFlagCodecName|media.ParseFlagParsedExtraDataSize|media.ParseFlagCodecTransferChr,
				ClassOther, hlsSupportedCodecs|media.CodecFlag(media.CodecWebVTT), media.HLSTimescale), nil
		}
		return 0, "", 0, RequestDesc{}, BadRequest("unidentified m3u8 request %q", fileName)
	}
	if rest, ok := matchPrefixPostfix(fileName, "encryption", ".key"); ok {
		return KindHLSEncKey, rest, 0, hlsDesc(
			ReqFlagSingleTrackPerMediaType,
			media.ParseBasicMetadataOnly,
			ClassOther, hlsSupportedCodecsTS, media.HLSTimescale), nil
	}
	if rest, ok := matchPrefixPostfix(fileName, prefixInit, ".mp4"); ok {
		return KindHLSInit, rest, allowClip, hlsDesc(
			ReqFlagSingleTrackPerMediaType,
			media.ParseBasicMetadataOnly|media.ParseFlagSaveRawAtoms,
			ClassOther, hlsSupportedCodecsMP4, media.HLSTimescale), nil
	}
	return 0, "", 0, RequestDesc{}, BadRequest("unidentified request %q", fileName)
}

// selectDASHDescriptor ports ngx_http_vod_dash_parse_uri_file_name
// (ngx_http_vod_dash.c:576-664). Prefix table (in C order): fragment+.m4s,
// init+.mp4, fragment+.webm, init+.webm, manifest+.mpd, fragment+.ttml,
// sub+.vtt.
func selectDASHDescriptor(fileName string) (Kind, string, uint32, RequestDesc, error) {
	const (
		expectSegment = uint32(0x1)
		multiStreams  = uint32(0x2)
		allowClip     = uint32(0x4)
	)
	dashDesc := func(d dashDescriptor) RequestDesc {
		return RequestDesc{
			Flags: d.flags, ParseType: d.parseType, Class: d.class,
			CodecsMask: d.codecsMask, Timescale: d.timescale,
		}
	}
	if rest, ok := matchPrefixPostfix(fileName, prefixFragment, ".m4s"); ok {
		return KindDASHFragment, rest, expectSegment, dashDesc(dashFragmentDesc), nil
	}
	if rest, ok := matchPrefixPostfix(fileName, prefixInit, ".mp4"); ok {
		return KindDASHInit, rest, allowClip, dashDesc(dashInitDesc), nil
	}
	if rest, ok := matchPrefixPostfix(fileName, prefixFragment, ".webm"); ok {
		return KindDASHWebMFragment, rest, expectSegment, RequestDesc{
			Flags:     ReqFlagSingleTrack,
			ParseType: media.ParseFlagFramesAll | media.ParseFlagInitialPTSDelay,
			Class:     ClassSegment, CodecsMask: dashSupportedCodecsWebM,
			Timescale: media.DASHTimescale}, nil
	}
	if rest, ok := matchPrefixPostfix(fileName, prefixInit, ".webm"); ok {
		return KindDASHWebMInit, rest, allowClip, RequestDesc{
			Flags:     ReqFlagSingleTrack,
			ParseType: media.ParseBasicMetadataOnly,
			Class:     ClassOther, CodecsMask: dashSupportedCodecsWebM,
			Timescale: media.DASHTimescale}, nil
	}
	if rest, ok := matchPrefixPostfix(fileName, prefixManifest, ".mpd"); ok {
		return KindDASHManifest, rest, multiStreams, dashDesc(dashManifestDesc), nil
	}
	if rest, ok := matchPrefixPostfix(fileName, prefixFragment, ".ttml"); ok {
		return KindDASHTTML, rest, expectSegment, RequestDesc{
			Flags:     ReqFlagSingleTrack,
			ParseType: media.ParseFlagFramesAll | media.ParseFlagExtraData,
			Class:     ClassSegment, CodecsMask: media.CodecFlag(media.CodecWebVTT),
			Timescale: ttmlTimescale}, nil
	}
	if rest, ok := matchPrefixPostfix(fileName, prefixSub, ".vtt"); ok {
		return KindDASHVTT, rest, allowClip, RequestDesc{
			Flags:     ReqFlagSingleTrack | ReqFlagParseAllClips,
			ParseType: media.ParseFlagFramesAll | media.ParseFlagExtraData,
			Class:     ClassOther, CodecsMask: media.CodecFlag(media.CodecWebVTT),
			Timescale: webVTTTimescale}, nil
	}
	return 0, "", 0, RequestDesc{}, BadRequest("unidentified request %q", fileName)
}

// Transcribed codec masks and timescales that live in sibling packages:
// hlsSupportedCodecs* mirrors internal/hls (ngx_http_vod_hls.c:19-39),
// webVTTTimescale ports WEBVTT_TIMESCALE, ttmlTimescale ports TTML_TIMESCALE.
const (
	webVTTTimescale = 1000
	ttmlTimescale   = 1000
)

var (
	hlsSupportedCodecsMP4 = codecFlagAVC | codecFlagHEVC | codecFlagAV1 |
		codecFlagAAC | codecFlagAC3 | codecFlagEAC3 | codecFlagMP3 | codecFlagDTS | codecFlagFLAC
	hlsSupportedCodecsTS = codecFlagAVC | codecFlagHEVC |
		codecFlagAAC | codecFlagAC3 | codecFlagEAC3 | codecFlagMP3 | codecFlagDTS
	hlsSupportedCodecs = hlsSupportedCodecsMP4 | hlsSupportedCodecsTS
)

// codecFlag* transcribes VOD_CODEC_FLAG (vod/media_format.h:121) without
// importing sibling packages (internal/hls imports this package, so the masks
// are restated here; internal/hls/requests.go is the canonical copy and the
// router test pins equality against media.CodecFlag).
const (
	codecFlagAVC  = uint64(1) << (uint64(media.CodecAVC) - 1)
	codecFlagHEVC = uint64(1) << (uint64(media.CodecHEVC) - 1)
	codecFlagAV1  = uint64(1) << (uint64(media.CodecAV1) - 1)
	codecFlagAAC  = uint64(1) << (uint64(media.CodecAAC) - 1)
	codecFlagAC3  = uint64(1) << (uint64(media.CodecAC3) - 1)
	codecFlagEAC3 = uint64(1) << (uint64(media.CodecEAC3) - 1)
	codecFlagMP3  = uint64(1) << (uint64(media.CodecMP3) - 1)
	codecFlagDTS  = uint64(1) << (uint64(media.CodecDTS) - 1)
	codecFlagFLAC = uint64(1) << (uint64(media.CodecFLAC) - 1)
)

func matchPrefixPostfix(s, prefix, postfix string) (string, bool) {
	if len(s) < len(prefix)+len(postfix) {
		return "", false
	}
	if !strings.HasPrefix(s, prefix) || !strings.HasSuffix(s, postfix) {
		return "", false
	}
	return s[len(prefix) : len(s)-len(postfix)], true
}

func cutPrefix(s, prefix string) (string, bool) {
	if !strings.HasPrefix(s, prefix) {
		return "", false
	}
	return s[len(prefix):], true
}

// tokenize ports ngx_http_vod_parse_uri_file_name
// (ngx_http_vod_request_parse.c:209-543): segment index, index shift,
// clip index, sequence/file index, track tokens, pts delay, languages,
// version. Only the single-sequence subset is supported (multi-sequence ABR
// is a PLAN.md non-goal): -f/-s tokens are rejected with 400, as are -p/-l
// tokens this server has no use for.
func tokenize(rest string, flags uint32, route *Route) error {
	multi := flags&0x2 != 0
	for mt := 0; mt < int(media.MediaTypeCount); mt++ {
		if multi {
			media.TrackMaskSetAll(&route.TracksMask[mt])
		} else {
			media.TrackMaskSetBit(&route.TracksMask[mt], 0)
		}
	}
	route.ClipIndex = invalidClipIndex

	s := rest
	// Segment index (PARSE_FILE_NAME_EXPECT_SEGMENT_INDEX).
	if flags&0x1 != 0 {
		var err error
		s, err = parseSegmentIndex(s, route)
		if err != nil {
			return err
		}
	} else {
		s = skipDash(s)
	}

	// Clip index: -c<N>, only when ALLOW_CLIP_INDEX is set. Without the
	// flag a leading 'c' falls through to the trailing-token checks and
	// fails with 400 ("did not consume the whole name").
	if strings.HasPrefix(s, "c") && flags&0x4 != 0 {
		var err error
		s, err = parseClipIndex(s, route)
		if err != nil {
			return err
		}
	}

	// Sequence selectors: -f<N> (index, 1-based) and -s<id> (sequence id).
	// This server has exactly one sequence, so the selection is validated and
	// then ignored - measured against the reference: f2/f9/s0/s2 all return
	// 200 with the same bytes as no selector, while f0 is a 400. Rejecting
	// every selector (the old behaviour) was a parity gap (backlog A3).
	if strings.HasPrefix(s, "f") || strings.HasPrefix(s, "s") {
		var err error
		s, err = parseSequenceSelectors(s, route)
		if err != nil {
			return err
		}
	}
	if isTrackToken(s) {
		var err error
		s, err = parseTrackTokens(s, route)
		if err != nil {
			return err
		}
	}

	// Transcode spec: -q<c><H>r<K>[b<B>] (B6, plan §5). It follows the track
	// tokens and precedes the -x<N> version token. A bad or non-canonical
	// token is a 400 like every other tokenize failure; a valid token on a
	// protocol or artifact that cannot transcode is a 404.
	if strings.HasPrefix(s, "qa") {
		tok, next := s, ""
		if i := strings.IndexByte(tok, '-'); i >= 0 {
			tok, next = tok[:i], tok[i:]
		}
		as, err := spec.ParseAudioToken(tok)
		if err != nil {
			return BadRequest("failed to parse audio transcode spec in %q: %v", rest, err)
		}
		if !audioTranscodeKind(route.Proto, route.Kind) {
			return unsupportedFormat("audio transcoding is not supported for this request")
		}
		route.AudioTranscode = &as
		s = skipDash(next)
	} else if strings.HasPrefix(s, "q") {
		tok, next := s, ""
		if i := strings.IndexByte(tok, '-'); i >= 0 {
			tok, next = tok[:i], tok[i:]
		}
		sp, err := spec.ParseToken(tok)
		if err != nil {
			return BadRequest("failed to parse transcode spec in %q: %v", rest, err)
		}
		if !transcodeKind(route.Proto, route.Kind) {
			return unsupportedFormat("transcoding is not supported for this request")
		}
		// A transcode selects its tracks explicitly (plan D13): an un-tokened
		// request means "no audio" and, without a video token, no video at
		// all, rather than the descriptor's "track 0 of every type" defaults.
		if !route.tracksExplicit {
			for mt := 0; mt < int(media.MediaTypeCount); mt++ {
				for i := range route.TracksMask[mt] {
					route.TracksMask[mt][i] = 0
				}
			}
		}
		route.Transcode = &sp
		s = skipDash(next)
	}

	// pts delay / languages: parsed by the reference; meaningless for a
	// single-file VOD server, rejected rather than silently ignored.
	if strings.HasPrefix(s, "p") || strings.HasPrefix(s, "l") {
		return BadRequest("unsupported token in %q", rest)
	}

	// Version: -x<N>, stored minus 1 (request_params_t.version).
	// The DASH -x3 track-spec suffix arrives here.
	if strings.HasPrefix(s, "x") {
		v, next, err := parseUintToken(s[1:])
		if err != nil || v <= 0 {
			return BadRequest("failed to parse version in %q", rest)
		}
		route.Version = v - 1
		s = skipDash(next)
	}

	if s != "" {
		return BadRequest("did not consume the whole name %q", rest)
	}
	return nil
}

// parseSequenceSelectors ports the sequence-selector loop of
// ngx_http_vod_parse_uri_file_name (ngx_http_vod_request_parse.c:296-415):
// -f<N> selects by 1-based index (first digit 1..9, at most two digits, and
// N <= MAX_SEQUENCES=32), -s<id> selects by sequence id (the id runs to the
// next '-', at most MAX_SEQUENCE_IDS=4 of them). A selector may be followed by
// a track spec and then another selector.
//
// The selection itself is dropped: a single-file VOD asset has one sequence, and
// the reference serves f2/s0 identically to an unselected request (measured
// 2026-10-20). Only the syntax is enforced, so malformed selectors keep the
// reference's 400.
func parseSequenceSelectors(s string, route *Route) (string, error) {
	const (
		maxSequences   = 32 // MAX_SEQUENCES (vod/media_set.h:21)
		maxSequenceIDs = 4  // MAX_SEQUENCE_IDS (vod/media_set.h:22)
	)
	ids := 0
	for {
		switch {
		case strings.HasPrefix(s, "f"):
			s = s[1:]
			if s == "" || s[0] < '1' || s[0] > '9' {
				return "", BadRequest("missing index following sequence selector")
			}
			n := int(s[0] - '0')
			s = s[1:]
			if s != "" && s[0] >= '0' && s[0] <= '9' {
				n = n*10 + int(s[0]-'0')
				s = s[1:]
				if n > maxSequences {
					return "", BadRequest("sequence index too big")
				}
			}
			_ = n // validated and ignored: one sequence
		case strings.HasPrefix(s, "s"):
			s = s[1:]
			ids++
			if ids > maxSequenceIDs {
				return "", BadRequest("too many sequence ids")
			}
			for s != "" && s[0] != '-' {
				s = s[1:]
			}
		default:
			return s, nil
		}
		s = skipDash(s)
		if isTrackToken(s) {
			var err error
			s, err = parseTrackTokens(s, route)
			if err != nil {
				return "", err
			}
		}
		if !strings.HasPrefix(s, "f") && !strings.HasPrefix(s, "s") {
			return s, nil
		}
	}
}

// skipDash ports the skip_dash macro (ngx_http_vod_request_parse.c:9-21):
// one optional '-' separator.
func skipDash(s string) string {
	return strings.TrimPrefix(s, "-")
}

// parseUintToken reads leading decimal digits; it reports an error when
// there are none, mirroring parse_utils_extract_uint32_token's "no digits"
// outcome (which the callers turn into VOD_BAD_REQUEST).
func parseUintToken(s string) (uint32, string, error) {
	i := 0
	var v uint32
	for i < len(s) && s[i] >= '0' && s[i] <= '9' {
		v = v*10 + uint32(s[i]-'0')
		i++
	}
	if i == 0 {
		return 0, s, BadRequest("expected a number in %q", s)
	}
	return v, s[i:], nil
}

// parseSegmentIndex ports the segment-index block
// (ngx_http_vod_request_parse.c:248-284): optional '-', 1-based index (0 is
// VOD_BAD_REQUEST), optional -i<N> shift added onto the index.
func parseSegmentIndex(s string, route *Route) (string, error) {
	s = skipDash(s)
	v, s, err := parseUintToken(s)
	if err != nil || v <= 0 {
		return s, BadRequest("failed to parse segment index")
	}
	seg := v - 1
	s = skipDash(s)
	if strings.HasPrefix(s, "i") {
		sh, next, err := parseUintToken(s[1:])
		if err != nil || sh <= 0 {
			return s, BadRequest("failed to parse segment index shift")
		}
		seg += sh
		s = skipDash(next)
	}
	route.SegmentIndex = seg
	return s, nil
}

// parseClipIndex ports the clip-index block (:290-306): -c<N>, 1-based,
// 0 is VOD_BAD_REQUEST.
func parseClipIndex(s string, route *Route) (string, error) {
	v, next, err := parseUintToken(s[1:])
	if err != nil || v <= 0 {
		return s, BadRequest("failed to parse clip index")
	}
	route.ClipIndex = v - 1
	return skipDash(next), nil
}

// isTrackToken reports whether s starts a v/a/t/da/dt token run.
func isTrackToken(s string) bool {
	return strings.HasPrefix(s, "v") || strings.HasPrefix(s, "a") ||
		strings.HasPrefix(s, "t") || strings.HasPrefix(s, "da") ||
		strings.HasPrefix(s, "dt")
}

// transcodeKind reports the artifacts a -q token may name: the HLS master, the
// media playlist and a WebVTT segment on both HLS locations, plus the segment
// artifact of the location's container — .ts on ProtoHLS, .m4s and the init on
// ProtoHLSFMP4 (B6c, plan T10).
//
// The pairing is deliberate. A transcoded stream's container follows its
// location (the route's Proto selects the muxer), so a .ts segment can only
// belong to a ProtoHLS stream and an fMP4 segment or init only to a
// ProtoHLSFMP4 one. Remux keeps the grammar it had (both locations serve fMP4
// segments; .ts parses on both) — the -q token is not a way to spell an
// artifact the container cannot produce. DASH output is Phase 3 (plan §1), so
// -q stays a 404 there.
func transcodeKind(proto Proto, k Kind) bool {
	switch k {
	case KindHLSMaster, KindHLSIndex, KindHLSVTT:
		return proto == ProtoHLS || proto == ProtoHLSFMP4
	case KindHLSTS:
		return proto == ProtoHLS
	case KindHLSFMP4, KindHLSInit:
		return proto == ProtoHLSFMP4
	}
	return false
}

// audioTranscodeKind reports the artifacts a -qa token may name: the master, the
// audio rendition's media playlist, and its init and segments, all on the fMP4
// HLS location (an audio rendition is always fMP4, so MPEG-TS and DASH are a
// 404).
func audioTranscodeKind(proto Proto, k Kind) bool {
	if proto != ProtoHLSFMP4 {
		return false
	}
	switch k {
	case KindHLSMaster, KindHLSIndex, KindHLSFMP4, KindHLSInit:
		return true
	}
	return false
}

// parseTrackTokens ports ngx_http_vod_extract_track_tokens (:139-207) and
// adds the stage-5b -da<N> token: v/a + optional index (absent or 0 = all
// streams of the type), '-' separated. An index above MAX_TRACK_COUNT sets
// nothing (reference logs a warning); anything else terminates the token run
// and the caller fails the request unless the remainder parses as a further
// known token.
//
// The masks are cleared lazily, on the first v/a token: a run made only of
// -da<N> leaves the descriptor's defaults alone (the master and the DASH
// manifest select every track), so `master-da2.m3u8` lists all tracks with a2
// as the default. -da<N> is order-insensitive like the other track tokens; the
// existence of track N is checked by ServeTracks, where the asset is known.
func parseTrackTokens(s string, route *Route) (string, error) {
	cleared := false
	clearMasks := func() {
		if cleared {
			return
		}
		cleared = true
		route.tracksExplicit = true
		for mt := 0; mt < int(media.MediaTypeCount); mt++ {
			for i := range route.TracksMask[mt] {
				route.TracksMask[mt][i] = 0
			}
		}
	}
	for {
		if s == "" {
			break
		}
		if strings.HasPrefix(s, "da") {
			rest := s
			idx, next, err := parseUintToken(s[2:])
			if err != nil || idx == 0 || idx > media.MaxTrackCount {
				return s, BadRequest("failed to parse default audio track in %q", rest)
			}
			route.DefaultAudio = int(idx)
			s = next
		} else if strings.HasPrefix(s, "dt") {
			rest := s
			idx, next, err := parseUintToken(s[2:])
			if err != nil || idx == 0 || idx > media.MaxTrackCount {
				return s, BadRequest("failed to parse default subtitle track in %q", rest)
			}
			route.DefaultSubtitle = int(idx)
			s = next
		} else {
			var mt media.MediaType
			switch s[0] {
			case 'v':
				mt = media.MediaTypeVideo
			case 'a':
				mt = media.MediaTypeAudio
			case 't':
				mt = media.MediaTypeSubtitle
			default:
				return s, nil
			}
			clearMasks()
			s = s[1:]
			var idx uint32
			i := 0
			for i < len(s) && s[i] >= '0' && s[i] <= '9' {
				idx = idx*10 + uint32(s[i]-'0')
				i++
			}
			s = s[i:]
			if idx == 0 {
				media.TrackMaskSetAll(&route.TracksMask[mt])
			} else if idx <= media.MaxTrackCount {
				media.TrackMaskSetBit(&route.TracksMask[mt], idx-1)
			}
		}
		if s == "" {
			break
		}
		if s[0] == '-' {
			s = s[1:]
			if s == "" {
				break
			}
			continue
		}
		return s, nil
	}
	return "", nil
}

// splitPath splits the escaped request path into proto, ID and artifact.
// The grammar is exactly three segments (/<proto>/<id>/<artifact>), porting
// the reference's one-path-component item (get_file_path_components = 1,
// ngx_http_vod_hls.c:1199, ngx_http_vod_dash.c:570) without the local-mode
// /local/.../content/ mount prefix.
//
// Each segment is percent-decoded on its own, so an escaped slash (%2F)
// stays inside the ID: it does not silently become a fourth segment. The
// Source is the authority on what an ID may contain (DirSource refuses
// separators), exactly as the router does not validate UUIDs. Empty segments,
// "." / "..", NUL, a wrong segment count and an unknown proto are a 404, the
// class the reference uses for a path outside its locations.
func splitPath(escapedPath string) (Proto, string, string, error) {
	if !strings.HasPrefix(escapedPath, "/") {
		escapedPath = "/" + escapedPath
	}
	raw := strings.Split(escapedPath[1:], "/")
	if len(raw) != 3 {
		return 0, "", "", NotFound("no location for %q", escapedPath)
	}
	parts := make([]string, len(raw))
	for i, seg := range raw {
		decoded, err := url.PathUnescape(seg)
		if err != nil {
			return 0, "", "", NotFound("bad path %q", escapedPath)
		}
		parts[i] = decoded
	}
	for _, seg := range parts {
		if seg == "" || seg == "." || seg == ".." || strings.ContainsRune(seg, 0) {
			return 0, "", "", NotFound("bad path %q", escapedPath)
		}
	}
	var proto Proto
	switch parts[0] {
	case "hls":
		proto = ProtoHLS
	case "hlsfmp4":
		proto = ProtoHLSFMP4
	case "dash":
		proto = ProtoDASH
	default:
		return 0, "", "", NotFound("no location for %q", escapedPath)
	}
	return proto, parts[1], parts[2], nil
}

// ParseRoute parses a request URI path into a Route. Callers pass the escaped
// path (r.URL.EscapedPath()); segments are decoded one at a time.
func ParseRoute(escapedPath string) (*Route, error) {
	proto, id, fileName, err := splitPath(escapedPath)
	if err != nil {
		return nil, err
	}
	if rest, ok := matchPrefixPostfix(fileName, prefixSub, ".ass"); ok {
		n, err := parseSubtitleTrackIndex(rest)
		if err != nil {
			return nil, err
		}
		return &Route{Proto: proto, ID: id, Kind: KindSubtitleASS, SubtitleIndex: n}, nil
	}
	if rest, ok := matchPrefixPostfix(fileName, prefixSub, ".sup"); ok {
		n, err := parseSubtitleTrackIndex(rest)
		if err != nil {
			return nil, err
		}
		return &Route{Proto: proto, ID: id, Kind: KindSubtitlePGS, SubtitleIndex: n}, nil
	}
	if rest, ok := cutPrefix(fileName, prefixAttachment); ok {
		index, err := parseDecimal(rest)
		if err != nil {
			return nil, err
		}
		return &Route{Proto: proto, ID: id, Kind: KindAttachment, AttachmentIndex: index}, nil
	}
	kind, rest, flags, desc, err := selectDescriptor(proto, fileName)
	if err != nil {
		return nil, err
	}
	route := &Route{Proto: proto, ID: id, Kind: kind, Desc: desc}
	if err := tokenize(rest, flags, route); err != nil {
		return nil, err
	}
	return route, nil
}

// prefixAttachment names the attachment route, attachment-<N>. It is not
// tokenized: there is no track grammar and no extension, only the index.
const prefixAttachment = "attachment-"

// parseDecimal reads the number of an attachment-<N> or sub-t<N>.ass name. Only
// decimal digits are accepted, so a sign, a blank, an extension or a number too
// large for an int is a 404, the same as any name the router does not know.
func parseDecimal(s string) (int, error) {
	if s == "" {
		return 0, NotFound("no number in the route")
	}
	for i := 0; i < len(s); i++ {
		if s[i] < '0' || s[i] > '9' {
			return 0, NotFound("%q is not a number", s)
		}
	}
	n, err := strconv.Atoi(s)
	if err != nil {
		return 0, NotFound("%q is out of range", s)
	}
	return n, nil
}

// parseSubtitleTrackIndex reads the N of sub-t<N>.ass and sub-t<N>.sup. N is
// the 1-based per-type subtitle number, the same as the t<N> token of the .vtt
// routes, so sub-t1.ass is the first subtitle track. Zero is a 404.
func parseSubtitleTrackIndex(rest string) (int, error) {
	digits, ok := cutPrefix(rest, "-t")
	if !ok {
		return 0, NotFound("%q is not a subtitle track", rest)
	}
	n, err := parseDecimal(digits)
	if err != nil {
		return 0, err
	}
	if n < 1 {
		return 0, NotFound("subtitle track 0 does not exist")
	}
	return n, nil
}
