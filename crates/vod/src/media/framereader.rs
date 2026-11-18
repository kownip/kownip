//! Frame I/O contracts. Ports of vod/input/frames_source.h and the writer chain
//! in vod/common.h (segment_writer_t). Kept as traits so the demuxers, the
//! filters and the muxers can be ported independently.

use super::{CodecId, Frame, MediaType};
use crate::error::Error;

/// Ports frames_source_t (vod/input/frames_source.h).
///
/// The read contract is the reference's: `read` returns `(buffer, false)`
/// while the frame has more bytes, and `(buffer, true)` on the last chunk. A
/// reader that cannot serve the requested bytes yet returns ERR_AGAIN and the
/// host performs the I/O (the read_cache planner decides which buffered range
/// to fetch) before calling back into the same frame position.
pub trait FrameReader {
    /// Positions the reader on a frame. `cache_hint` is the reference's
    /// cache_hint (which stream the frame belongs to, so interleaved
    /// audio-first files can be served with a look-behind hint).
    fn start_frame(&mut self, f: &Frame, cache_hint: i32);
    /// Returns the next chunk of the current frame.
    fn read(&mut self) -> Result<(Vec<u8>, bool), Error>;
    /// Tells the caller the returned slices may not be reused (the reference
    /// drops its zero-copy optimisation in that case).
    fn disable_buffer_reuse(&mut self);
    /// Advances without reading (frames_source.skip_frames).
    fn skip_frames(&mut self, n: u32);
}

type WriteFn<'a> = Box<dyn FnMut(&[u8]) -> Result<(), Error> + 'a>;

/// Ports segment_writer_t (vod/common.h): a two-ended chain, so encryption
/// composes as a wrapper that replaces `write_tail` around any muxer.
#[derive(Default)]
pub struct SegmentWriter<'a> {
    /// Nulled by writers that must know the total size before the head can be
    /// emitted (simulation-only passes).
    pub write_head: Option<WriteFn<'a>>,
    pub write_tail: Option<WriteFn<'a>>,
}

impl<'a> SegmentWriter<'a> {
    /// A writer whose tail appends to `f`.
    pub fn with_tail(f: impl FnMut(&[u8]) -> Result<(), Error> + 'a) -> SegmentWriter<'a> {
        SegmentWriter {
            write_head: None,
            write_tail: Some(Box::new(f)),
        }
    }

    /// Writes to the tail end, or the head if the tail is unset.
    pub fn write(&mut self, p: &[u8]) -> Result<(), Error> {
        if let Some(t) = self.write_tail.as_mut() {
            return t(p);
        }
        if let Some(h) = self.write_head.as_mut() {
            return h(p);
        }
        Ok(())
    }
}

/// A writer that only counts, mirroring the reference's simulate pass: the same
/// writer chain runs with a counting tail so the exact output size is known
/// before a byte is emitted (used for Content-Length and for the iframe
/// playlist's byte offsets).
#[derive(Default)]
pub struct CountingWriter {
    pub n: u64,
}

impl CountingWriter {
    pub fn write(&mut self, p: &[u8]) -> Result<(), Error> {
        self.n += p.len() as u64;
        Ok(())
    }
}

/// The shared shape of a parsed frame table, used by the golden tests to
/// compare a demuxer's output against the reference's.
#[derive(Clone, Debug, Default)]
pub struct FrameTable {
    pub track_index: u32,
    pub media_type: MediaType,
    pub codec_id: CodecId,
    pub timescale: u32,
    pub frame_count: u32,
    pub key_frames: u32,
    /// In the track's timescale.
    pub first_dts: u64,
    pub last_end_dts: u64,
    pub total_duration: u64,
    pub total_size: u64,
    pub min_frame_duration: u32,
    /// A small prefix of the table (offset, size, key, duration, pts_delay) so
    /// a diff points at the offending frame instead of a count.
    pub first_frames: Vec<Frame>,
}
