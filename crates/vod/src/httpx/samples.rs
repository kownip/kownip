//! Sample span planning and frame slicing for segment writers.
use crate::{
    error::Result,
    media::{self, Frame, Packing},
};

/// Find the smallest contiguous span covering all nonempty, non-overflowing frames.
pub fn sample_span(groups: &[&[Frame]]) -> Option<(u64, u64)> {
    let mut lo = u64::MAX;
    let mut hi = 0;
    for frame in groups.iter().flat_map(|group| group.iter()) {
        if frame.size == 0 {
            continue;
        }
        let Some(end) = frame.offset.checked_add(frame.size as u64) else {
            continue;
        };
        lo = lo.min(frame.offset);
        hi = hi.max(end);
    }
    (hi > lo).then_some((lo, hi))
}

/// Slice a frame from a file span, preserving the Go handler's error messages.
pub fn sample_frame<'a>(src: &'a [u8], base: u64, frame: &Frame) -> Result<&'a [u8]> {
    if frame.offset < base {
        return Err(super::not_found(format!(
            "frame at offset {} below span base {base}",
            frame.offset
        )));
    }
    let lo = frame.offset - base;
    let end = lo
        .checked_add(frame.size as u64)
        .filter(|&end| end <= src.len() as u64)
        .ok_or_else(|| {
            super::not_found(format!(
                "frame at offset {} size {} beyond buffer",
                frame.offset, frame.size
            ))
        })?;
    Ok(&src[lo as usize..end as usize])
}

/// Replace `frames`, which point at stored bytes in `src` (a file span from
/// `base`), with the unpacked frames: their bytes go to the end of `src` and
/// the frames point there. `room` is what the segment may still unpack.
pub fn unpack_frames(
    packing: &Packing,
    frames: &mut [Frame],
    src: &mut Vec<u8>,
    base: u64,
    room: &mut usize,
) -> Result<()> {
    if *packing == Packing::None {
        return Ok(());
    }
    for frame in frames {
        // `sample_span` skips an empty frame, so `src` may not reach it.
        let stored = if frame.size == 0 {
            &[]
        } else {
            sample_frame(src, base, frame)?
        };
        let data = packing
            .unpack(stored, media::MAX_UNPACKED_FRAME.min(*room))
            .map_err(|e| {
                super::not_found(format!(
                    "frame at offset {} size {}: {e}",
                    frame.offset, frame.size
                ))
            })?
            .into_owned();
        *room -= data.len();
        frame.offset = base + src.len() as u64;
        frame.size = data.len() as u32;
        src.extend_from_slice(&data);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mkv::repack::zlib;

    /// Frames stored one after the other, and their bytes.
    fn stored(frames: &[&[u8]]) -> (Vec<Frame>, Vec<u8>) {
        let mut src = Vec::new();
        let table = frames
            .iter()
            .map(|stored| {
                src.extend_from_slice(stored);
                Frame {
                    offset: 100 + (src.len() - stored.len()) as u64,
                    size: stored.len() as u32,
                    ..Default::default()
                }
            })
            .collect();
        (table, src)
    }

    #[test]
    fn unpacked_frames_replace_the_stored_ones() {
        let (mut frames, mut src) = stored(&[b"one", b"two"]);
        // All of its bytes are stripped: it has no place in the span.
        frames.push(Frame::default());
        let strip = Packing::Strip(b"a ".to_vec());
        let mut room = 100;
        unpack_frames(&strip, &mut frames, &mut src, 100, &mut room).unwrap();
        let data: Vec<_> = frames
            .iter()
            .map(|f| sample_frame(&src, 100, f).unwrap())
            .collect();
        assert_eq!(data, [&b"a one"[..], b"a two", b"a "]);
        assert_eq!(room, 100 - 12);

        let (mut frames, mut src) = stored(&[b"one"]);
        let before = (frames.clone(), src.clone());
        unpack_frames(&Packing::None, &mut frames, &mut src, 100, &mut room).unwrap();
        assert_eq!((frames, src), before);
    }

    #[test]
    fn a_segment_stops_at_its_limit() {
        let bomb = zlib(&[0; 1000]);
        let unpack = |mut room| {
            let (mut frames, mut src) = stored(&[&bomb[..]; 4]);
            unpack_frames(&Packing::Zlib, &mut frames, &mut src, 100, &mut room)
        };
        unpack(4000).unwrap();
        let err = unpack(3999).unwrap_err();
        assert_eq!(super::super::status_code(&err), 404);
        assert!(err.to_string().contains("over the size limit"), "{err}");
    }

    #[test]
    fn plans_and_slices_interleaved_samples() {
        let frames = [
            Frame {
                offset: 12,
                size: 2,
                ..Default::default()
            },
            Frame {
                offset: 8,
                size: 3,
                ..Default::default()
            },
            Frame {
                offset: u64::MAX,
                size: 2,
                ..Default::default()
            },
        ];
        assert_eq!(sample_span(&[&frames]), Some((8, 14)));
        assert_eq!(sample_frame(b"abcdef", 8, &frames[0]).unwrap(), b"ef");
        assert_eq!(
            super::super::status_code(&sample_frame(b"abc", 9, &frames[1]).unwrap_err()),
            404
        );
        assert_eq!(
            super::super::status_code(&sample_frame(b"abc", 8, &frames[0]).unwrap_err()),
            404
        );
    }
}
