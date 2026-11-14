//! Time rescaling. Ports the two macros in vod/media_format.h:11-12 — the
//! rounding rule is a contract, not an implementation detail: every manifest
//! duration, segment boundary and trun duration flows through it, and the
//! reference's own test suite compares these values.

/// Ports rescale_time (vod/media_format.h:11):
///
/// ```text
/// (((uint64_t)time) * new_scale + cur_scale / 2) / cur_scale
/// ```
///
/// i.e. round-half-up on the half-scaling addition, which is NOT the same as
/// rounding to nearest at the end: the bias is added before the division.
pub fn rescale_time(time: u64, cur_scale: u32, new_scale: u32) -> u64 {
    if cur_scale == 0 {
        return 0;
    }
    time.wrapping_mul(new_scale as u64)
        .wrapping_add(cur_scale as u64 / 2)
        / cur_scale as u64
}

/// Ports rescale_time_neg (vod/media_format.h:12). The sign is applied around
/// the call, so a negative input rounds its MAGNITUDE half-up and is then
/// negated — it is not a symmetric round-toward-zero.
pub fn rescale_time_neg(time: i64, cur_scale: u32, new_scale: u32) -> i64 {
    if time >= 0 {
        rescale_time(time as u64, cur_scale, new_scale) as i64
    } else {
        (rescale_time(time.wrapping_neg() as u64, cur_scale, new_scale) as i64).wrapping_neg()
    }
}

/// The operation the segmenter and the demuxers perform constantly (the C
/// spells out time*timescale/1000 in several places, e.g. mp4_parser.c:738 and
/// :833). Kept separate from `rescale_time` because the C does not consistently
/// use the rounding macro here, and mixing the two would shift segment
/// boundaries by a tick.
pub fn milliseconds_to_ticks(millis: u64, timescale: u32) -> u64 {
    millis.wrapping_mul(timescale as u64) / 1000
}

/// Ports the reverse: (ticks * 1000) / timescale.
pub fn ticks_to_milliseconds(ticks: u64, timescale: u32) -> u32 {
    if timescale == 0 {
        return 0;
    }
    (ticks.wrapping_mul(1000) / timescale as u64) as u32
}
