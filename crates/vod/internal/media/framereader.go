package media

// Frame I/O contracts. Ports of vod/input/frames_source.h and the writer chain
// in vod/common.h (segment_writer_t). Kept as interfaces so the demuxers, the
// filters and the muxers can be ported independently.

// FrameReader ports frames_source_t (vod/input/frames_source.h).
//
// The read contract is the reference's: Read returns (buffer, frameDone=false)
// while the frame has more bytes, and frameDone=true on the last chunk. A
// reader that cannot serve the requested bytes yet returns ErrAgain and the
// host performs the I/O (the read_cache planner decides which buffered range to
// fetch) before calling back into the same frame position.
type FrameReader interface {
	// StartFrame positions the reader on a frame. cacheHint is the reference's
	// cache_hint (which stream the frame belongs to, so interleaved audio-first
	// files can be served with a look-behind hint).
	StartFrame(f *Frame, cacheHint int)
	// Read returns the next chunk of the current frame.
	Read() (buf []byte, frameDone bool, err error)
	// DisableBufferReuse tells the caller the returned slices may not be reused
	// (the reference drops its zero-copy optimisation in that case).
	DisableBufferReuse()
	// SkipFrames advances without reading (frames_source.skip_frames).
	SkipFrames(n uint32)
}

// SegmentWriter ports segment_writer_t (vod/common.h): a two-ended chain, so
// encryption composes as a wrapper that replaces WriteTail around any muxer.
type SegmentWriter struct {
	// WriteHead is nulled by writers that must know the total size before the
	// head can be emitted (simulation-only passes).
	WriteHead func(p []byte) error
	WriteTail func(p []byte) error
	Context   any
}

// Write writes to the tail end, or the head if the tail is unset.
func (w *SegmentWriter) Write(p []byte) error {
	if w.WriteTail != nil {
		return w.WriteTail(p)
	}
	if w.WriteHead != nil {
		return w.WriteHead(p)
	}
	return nil
}

// CountingWriter is a SegmentWriter that only counts, mirroring the reference's
// simulate pass: the same writer chain runs with a counting tail so the exact
// output size is known before a byte is emitted (used for Content-Length and
// for the iframe playlist's byte offsets).
type CountingWriter struct {
	N uint64
}

func (c *CountingWriter) Write(p []byte) error { c.N += uint64(len(p)); return nil }

// FrameTable is the shared shape of a parsed frame table, used by the golden
// tests to compare a demuxer's output against the reference's.
type FrameTable struct {
	TrackIndex uint32
	MediaType  MediaType
	CodecID    CodecID
	Timescale  uint32
	FrameCount uint32
	KeyFrames  uint32
	// FirstDTS/LastEndDTS are in the track's timescale.
	FirstDTS, LastEndDTS uint64
	TotalDuration        uint64
	TotalSize            uint64
	MinFrameDuration     uint32
	// FirstFrames is a small prefix of the table (offset, size, key, duration,
	// pts_delay) so a diff points at the offending frame instead of a count.
	FirstFrames []Frame
}
