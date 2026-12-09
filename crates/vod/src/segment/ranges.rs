use super::*;
#[derive(Clone, Debug)]
pub struct ClipRangesParams<'a> {
    pub conf: &'a Conf,
    pub timing: media::ClipTiming,
    pub segment_index: u32,
    pub first_key_frame_offset: i64,
    pub key_frame_durations: Option<Vec<u32>>,
    pub allow_last_segment: bool,
    pub last_segment_end: u64,
    pub initial_segment_index: u32,
    pub time: u64,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipRangesResult {
    pub min_clip_index: u32,
    pub max_clip_index: u32,
    pub clip_time: u64,
    pub ranges: Vec<media::Range>,
    pub clip_count: u32,
    pub clip_relative_segment_index: u32,
}
impl Conf {
    pub fn segment_index_discontinuity(
        &self,
        initial: u32,
        timing: &media::ClipTiming,
        mut time: u64,
    ) -> Result<u32, Error> {
        let mut index = initial;
        let mut found = None;
        for (i, &duration) in timing.durations.iter().enumerate() {
            let ct = timing.times[i];
            if time < ct {
                return Err(ERR_BAD_REQUEST.clone());
            }
            if time < ct.wrapping_add(duration as u64) {
                found = Some(ct);
                break;
            }
            let limit = self.segment_count(self.start_offset(index).wrapping_add(duration as u64));
            if limit == INVALID_SEGMENT_COUNT {
                return Err(ERR_BAD_DATA.clone());
            }
            index = if limit <= index {
                index.wrapping_add(1)
            } else {
                limit
            };
        }
        time = time.wrapping_sub(found.ok_or_else(|| ERR_BAD_REQUEST.clone())?);
        while index < self.bootstrap_count {
            let d = self.bootstrap_durations[index as usize] as u64;
            if time < d {
                return Ok(index);
            }
            time -= d;
            index += 1;
        }
        Ok(index.wrapping_add((time / self.segment_duration) as u32))
    }
}
pub fn start_end_ranges_no_discontinuity(
    p: &ClipRangesParams<'_>,
) -> Result<ClipRangesResult, Error> {
    let base = if p.timing.segment_base_time == media::SEGMENT_BASE_TIME_RELATIVE {
        0
    } else {
        p.timing.segment_base_time
    };
    let start_time = p.timing.first_time.wrapping_sub(base);
    let end_time = start_time.wrapping_add(p.timing.total_duration);
    let last = if p.last_segment_end == 0 {
        end_time
    } else {
        p.last_segment_end
    };
    let count = p.conf.segment_count(end_time);
    if count == INVALID_SEGMENT_COUNT {
        return Err(ERR_BAD_DATA.clone());
    }
    let empty = || ClipRangesResult {
        min_clip_index: 1,
        max_clip_index: 0,
        ..Default::default()
    };
    if p.segment_index >= count {
        return Ok(empty());
    }
    let (mut start, mut end) = p.conf.start_end_offsets(p.segment_index);
    if end < start_time || (end > end_time && !p.allow_last_segment) {
        return Err(ERR_BAD_REQUEST.clone());
    }
    start = start.max(start_time);
    if let Some(durs) = &p.key_frame_durations {
        let mut a = AlignContext {
            offset: (start_time as i64).wrapping_add(p.first_key_frame_offset),
            durations: durs.clone(),
            pos: 0,
        };
        start = align_to_key_frames(&mut a, start as i64, last as i64) as u64;
        let limit = if last == u64::MAX { last } else { last + 1 };
        end = align_to_key_frames(&mut a, end as i64, limit as i64) as u64;
        if end > last {
            if !p.allow_last_segment {
                return Err(ERR_BAD_REQUEST.clone());
            }
            end = last;
        }
    }
    if p.segment_index.wrapping_add(1) >= count {
        end = last;
    }
    let durations = &p.timing.durations;
    let mut min = None;
    let mut max = durations.len().wrapping_sub(1);
    let mut clip_time = 0;
    let mut clip_start = start_time;
    for (i, &d) in durations.iter().enumerate() {
        let next = clip_start.wrapping_add(d as u64);
        if start >= next {
            clip_start = next;
            continue;
        }
        if start >= clip_start {
            min = Some(i);
            clip_time = clip_start;
        }
        if end <= next {
            max = i;
            break;
        }
        clip_start = next;
    }
    let Some(min) = min else { return Ok(empty()) };
    let mut ranges = Vec::new();
    let mut rel_start = start.wrapping_sub(clip_time);
    let mut rel_end = end.wrapping_sub(clip_time);
    // The index walks the duration and original-time tables together, as Go's
    // `for i := min; i <= max; i++` does.
    #[allow(clippy::needless_range_loop)]
    for i in min..=max {
        let e = if i >= max {
            rel_end
        } else {
            durations[i] as u64
        };
        ranges.push(media::Range {
            timescale: 1000,
            start: rel_start,
            end: e,
            original_clip_time: p.timing.original_times[i] as i64,
        });
        if i < max {
            rel_start = 0;
            rel_end = rel_end.wrapping_sub(durations[i] as u64);
        }
    }
    let clip_initial = p.conf.segment_index_no_discontinuity(
        (ranges.last().unwrap().original_clip_time as u64).wrapping_sub(base),
    );
    Ok(ClipRangesResult {
        min_clip_index: min as u32,
        max_clip_index: max as u32,
        clip_time: clip_time.wrapping_add(base),
        clip_count: (max - min + 1) as u32,
        clip_relative_segment_index: p.segment_index.wrapping_sub(clip_initial),
        ranges,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn timing(d: &[u32], t: &[u64]) -> media::ClipTiming {
        media::ClipTiming {
            durations: d.to_vec(),
            times: t.to_vec(),
            original_times: t.to_vec(),
            segment_base_time: media::SEGMENT_BASE_TIME_RELATIVE,
            total_duration: d.iter().map(|&n| n as u64).sum(),
            first_time: t[0],
            ..Default::default()
        }
    }
    fn p<'a>(conf: &'a Conf, timing: media::ClipTiming, index: u32) -> ClipRangesParams<'a> {
        ClipRangesParams {
            conf,
            timing,
            segment_index: index,
            first_key_frame_offset: 0,
            key_frame_durations: None,
            allow_last_segment: true,
            last_segment_end: 0,
            initial_segment_index: 0,
            time: 0,
        }
    }
    #[test]
    fn no_discontinuity_ranges() {
        let mut c = Conf {
            segment_duration: 9000,
            ..Default::default()
        };
        c.init_config().unwrap();
        let mut req = p(&c, timing(&[34469], &[0]), 4);
        let r = start_end_ranges_no_discontinuity(&req).unwrap();
        assert_eq!(
            (r.clip_count, r.min_clip_index, r.max_clip_index),
            (0, 1, 0)
        );
        req.segment_index = 3;
        let r = start_end_ranges_no_discontinuity(&req).unwrap();
        assert_eq!(r.clip_count, 1);
        assert_eq!(r.ranges.len(), 1);
        assert_eq!(
            (r.ranges[0].start, r.ranges[0].end, r.ranges[0].timescale),
            (27000, 34469, 1000)
        );
        req.segment_index = 0;
        let r = start_end_ranges_no_discontinuity(&req).unwrap();
        assert_eq!((r.ranges[0].start, r.ranges[0].end), (0, 9000));
        let req = p(&c, timing(&[34469, 46738, 24936], &[0, 34469, 81207]), 3);
        let r = start_end_ranges_no_discontinuity(&req).unwrap();
        assert_eq!(
            (r.clip_count, r.min_clip_index, r.max_clip_index),
            (2, 0, 1)
        );
        assert_eq!((r.ranges[0].start, r.ranges[0].end), (27000, 34469));
        assert_eq!((r.ranges[1].start, r.ranges[1].end), (0, 1531));
    }
}
