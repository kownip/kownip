// Package httpx is the request layer: URI grammar -> request descriptor ->
// handler, plus range/HEAD handling and the metadata cache.
//
// Ports the glue from ngx_http_vod_module.c and ngx_http_vod_request_parse.c.
// The reference's key idea (CONTEXT.md §3 Stage 0) is that the *filename*
// carries the whole request in a tiny grammar, and a static table of request
// descriptors binds (requested tracks, parse flags, request class) to a handler.
// Keeping that shape is what makes the server stateless and CDN-friendly.
package httpx

import "github.com/kownip/vod/internal/media"

// RequestClass ports REQUEST_CLASS_* (ngx_http_vod_submodule.h:24-27). The class
// is what decides whether a request needs the frame table at all: manifests
// parse almost nothing, segments parse every frame (CONTEXT.md §6).
type RequestClass uint32

const (
	ClassManifest RequestClass = 0x01
	ClassSegment  RequestClass = 0x02
	ClassThumb    RequestClass = 0x04
	ClassOther    RequestClass = 0x08 // dash init, hls iframes manifest, master, key
)

// Request flags port REQUEST_FLAG_* (vod/media_format.h:77-83).
const (
	ReqFlagSingleTrack             uint32 = 0x01
	ReqFlagSingleTrackPerMediaType uint32 = 0x02
	ReqFlagTimeDependentOnLive     uint32 = 0x04
	ReqFlagParseAllClips           uint32 = 0x08
	ReqFlagLookAheadSegments       uint32 = 0x10
	ReqFlagNoDiscontinuity         uint32 = 0x20
	ReqFlagForcePlaylistTypeVOD    uint32 = 0x40
)

// RequestDesc ports ngx_http_vod_request_t (ngx_http_vod_submodule.h): the
// "single most important concept for the port" per CONTEXT.md §3 Stage 0.
//
// The reference's table is static; Go keeps the same fields but the handlers are
// methods on an engine so they can close over configuration.
type RequestDesc struct {
	Flags      uint32
	ParseType  uint32
	Class      RequestClass
	CodecsMask uint64
	Timescale  uint32

	// HandleMeta produces manifest-type responses (playlists, MPD, init
	// segments, encryption keys). Nil for segment descriptors.
	HandleMeta func(*Ctx) (MetaResponse, error)

	// InitFrames sets up the frame-processing chain for a segment response.
	// Nil for non-segment descriptors.
	InitFrames func(*Ctx, *media.SegmentWriter) (media.FrameProcessor, error)
}

// MetaResponse is a manifest-type body. ContentType is emitted verbatim, e.g.
// "application/vnd.apple.mpegurl" or "application/dash+xml".
type MetaResponse struct {
	Body        []byte
	ContentType string
	// MultiPart signals the reference's chunked responses (playlists built from
	// several buffers); Go emits Body whole and sets Content-Length.
	MultiPart bool
}

// Ctx is the per-request context (ngx_http_vod_ctx_t): the parsed request, the
// media set, and the buffers in flight.
type Ctx struct {
	// Path is the mapped filesystem path (local mode) after sanitisation.
	Path string
	// URI is the request path the grammar parsed.
	URI string

	// RequestParams mirrors the tokens parsed out of the request filename, e.g.
	// index-v1-a1.m3u8 or fragment-i3-c2-v1-42.m4s. Zero values mean "not
	// specified"; -1 in the C is SignalledByAbsence here.
	Params RequestParams

	// Desc is the descriptor the grammar selected.
	Desc *RequestDesc

	// Media is the parsed asset (one file => one clip => one sequence).
	Media *media.MediaSet

	// Writer receives the response bytes; encryption and filters wrap it.
	Writer media.SegmentWriter
}

// RequestParams is the parsed filename grammar (ngx_http_vod_request_parse.c).
type RequestParams struct {
	SegmentIndex uint32
	// SegmentIndexShift is the "i<N>" token, emitted only in discontinuity mode.
	SegmentIndexShift uint32
	// ClipIndex is the "c<N>" token.
	ClipIndex uint32
	// SequenceIndex is the "s<id>"/"f<N>" token (multi-sequence assets).
	SequenceIndex uint32
	// Tracks are the "v<N>"/"a<N>" tokens; 0 means "not specified".
	VideoTrackIndex uint32
	AudioTrackIndex uint32
	// SubtitleTrackIndex is the "s<N>" subtitle token in some HLS forms.
	SubtitleTrackIndex uint32
	// HasSegmentIndex distinguishes "seg 0" from "no index present".
	HasSegmentIndex bool
}

// ParseFileFlags port PARSE_FILE_NAME_* (ngx_http_vod_request_parse.h). These
// gate which tokens a descriptor accepts at all (ALLOW_CLIP_INDEX etc.).
type ParseFileFlags uint32

const (
	ParseFileNameAllowClipIndex ParseFileFlags = 0x01
	// ... further flags are added as the router is ported (T8).
)
