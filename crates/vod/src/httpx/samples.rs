//! Sample span planning and frame slicing for segment writers.
use crate::{error::Result, media::Frame};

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

#[cfg(test)]
mod tests {
    use super::*;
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
