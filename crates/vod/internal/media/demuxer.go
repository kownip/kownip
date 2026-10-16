package media

import "errors"

// ErrAgain is the Go spelling of VOD_AGAIN (vod/common.h).
//
// The reference's whole I/O model is built on it: a parser that needs more
// bytes stops mid-work, the caller performs the read, and the parser is
// re-entered. Both the metadata reader and every frame source must honour it.
// Anything that "just returns an error" where the C returns VOD_AGAIN is a bug,
// because the pipeline has no other way to resume.
var ErrAgain = errors.New("vod: need more data")

// ReadRequest ports media_format_read_request_t (vod/media_format.h:320-324):
// what the caller must read before calling back.
type ReadRequest struct {
	Offset uint64
	Size   uint64
	Flags  uint32
}

// Media read flags (vod/media_format.h:40-41).
const (
	ReadFlagReallocBuffer  uint32 = 0x1
	ReadFlagAllowEmptyRead uint32 = 0x2
)

// BaseMetadata ports media_base_metadata_t (vod/media_format.h:340-344): what a
// demuxer keeps from the metadata phase to serve frame requests later.
type BaseMetadata interface {
	// Tracks returns the parsed tracks (metadata only, no frames) in the order
	// the demuxer will emit them. The MP4 reader sorts video first when
	// key-frame alignment is on (mp4_parser.c:3232-3236).
	Tracks() []Track
	// DurationAndTimescale returns the "longest track wins" summary
	// (mp4_parser.c:2980-2985).
	DurationAndTimescale() (duration uint64, timescale uint32)
}

// MetadataReader ports the read_metadata half of media_format_t
// (vod/media_format.h:358-362): it is fed successive buffers of the file and
// returns the metadata parts once they are all present.
type MetadataReader interface {
	// ReadMetadata consumes the buffer starting at offset. It returns either
	// (parts, ReadRequest{}, nil) when metadata parsing can proceed, or
	// (nil, req, ErrAgain) asking the caller for another read.
	ReadMetadata(offset uint64, buf []byte) (parts [][]byte, req ReadRequest, err error)
}

// Demuxer mirrors media_format_t (vod/media_format.h:335-400).
//
// Deviation: the C carries five raw function pointers plus clipper hooks; Go
// splits the same work into an interface with named methods and drops the
// clipper (progressive-download) path, which we do not port.
type Demuxer interface {
	// ID is the FORMAT_ID_* value; Name is the diagnostic name ("mp4", "mkv").
	ID() FormatID
	Name() string

	// InitMetadataReader is format identification: it inspects the first bytes
	// and either accepts the file or returns ErrNotThisFormat so the caller can
	// try the next demuxer in the list (ngx_http_vod_identify_format,
	// ngx_http_vod_module.c:1844).
	InitMetadataReader(buf []byte, maxMetadataSize uint64) (MetadataReader, error)

	// ParseMetadata turns metadata parts into tracks (mp4_parser_parse_basic_metadata,
	// mkv_metadata_parse).
	ParseMetadata(p ParseParams, parts [][]byte) (BaseMetadata, error)

	// ReadFrames materialises the frame table for the requested range. It may
	// return ErrAgain with a ReadRequest; frameData is the buffer the caller
	// filled in response (nil on the first call).
	ReadFrames(p ParseParams, base BaseMetadata, seg SegmenterConf,
		cache ReadCacheState, frameData []byte) (TrackArray, ReadRequest, error)
}

// ErrNotThisFormat mirrors VOD_NOT_FOUND from a demuxer's identification step:
// "this file is not mine", not a failure.
var ErrNotThisFormat = errors.New("vod: not this format")

// SegmenterConf is the slice of the segmenter the demuxers need (the C passes
// the whole segmenter_conf_t into read_frames for align_to_key_frames and the
// segmenter's own parse type, media_format.h:390-398).
type SegmenterConf interface {
	AlignToKeyFrames() bool
	// ParseType is the extra parse flags the segmenter requires (FRAMES_DURATION,
	// +FRAMES_IS_KEY when aligning) — see ngx_http_vod_init_parse_params_metadata.
	ParseType() uint32
}

// ReadCacheState is the frame-I/O planner's state (vod/input/read_cache.h): a
// ring of buffers that frame sources serve data from.
type ReadCacheState interface {
	// Reset drops every buffered range.
	Reset()
}

// FrameProcessor mirrors a media filter's process function
// (media_filter_t.process, vod/hls/media_filter.h): the filter chain is applied
// both to write bytes and, with a counting writer, to compute the exact output
// size (CONTEXT.md §3 Stage 5).
type FrameProcessor interface {
	ProcessFrame(f *Frame) error
}
