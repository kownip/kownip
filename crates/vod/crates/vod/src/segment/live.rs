use super::*;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LiveWindow {
    pub start_time: u64,
    pub start_clip_offset: u32,
    pub start_clip_index: u32,
    pub end_time: u64,
    pub end_clip_offset: u32,
    pub end_clip_index: u32,
}
pub fn live_window_start_end(
    conf: &Conf,
    timing: &media::ClipTiming,
    mut window_duration: i64,
    mut presentation_end: bool,
    original_discontinuity: bool,
    seq: Option<&SequenceInfo>,
    now: u64,
) -> Result<(LiveWindow, bool, i64), Error> {
    if conf.bootstrap_count != 0 || conf.count_policy != CountPolicy::LastShort {
        return Err(ERR_BAD_MAPPING.clone());
    }
    let count = timing.durations.len();
    let (mut end_index, mut end_offset, mut end_time) = if window_duration <= 0 {
        let i = count - 1;
        window_duration = window_duration.wrapping_neg();
        (
            Some(i),
            timing.durations[i],
            timing.times[i].wrapping_add(timing.durations[i] as u64),
        )
    } else {
        (None, 0, now)
    };
    if !presentation_end {
        if let Some(s) = seq {
            if s.key_frame_durations.is_some() && s.last_key_frame_time < end_time {
                end_time = s.last_key_frame_time;
                end_index = None;
            }
        }
    }
    if end_index.is_none() {
        if end_time <= timing.first_time {
            return Err(ERR_BAD_MAPPING.clone());
        }
        let i = (0..count)
            .rev()
            .find(|&i| end_time > timing.times[i])
            .unwrap();
        if end_time < timing.times[i].wrapping_add(timing.durations[i] as u64) {
            end_offset = end_time.wrapping_sub(timing.times[i]) as u32;
        } else {
            end_offset = timing.durations[i];
            end_time = timing.times[i].wrapping_add(end_offset as u64);
        }
        end_index = Some(i);
    }
    let mut ei = end_index.unwrap();
    if !presentation_end || ei < count - 1 || end_offset < timing.durations[ei] {
        presentation_end = false;
        let base = if timing.segment_base_time == media::SEGMENT_BASE_TIME_RELATIVE {
            timing.times[ei]
        } else {
            timing.segment_base_time
        };
        end_time = base.wrapping_add(
            (end_time.wrapping_sub(base) / conf.segment_duration)
                .wrapping_mul(conf.segment_duration),
        );
        if end_time <= timing.times[ei] {
            if ei == 0 {
                return Err(ERR_BAD_MAPPING.clone());
            }
            ei -= 1;
            end_offset = timing.durations[ei];
            end_time = timing.times[ei].wrapping_add(end_offset as u64);
        } else {
            if let Some(s) = seq {
                if let Some(d) = &s.key_frame_durations {
                    let mut a = AlignContext {
                        offset: (timing.first_time as i64).wrapping_add(s.first_key_frame_offset),
                        durations: d.clone(),
                        pos: 0,
                    };
                    let end = timing.times[ei].wrapping_add(timing.durations[ei] as u64);
                    end_time = align_to_key_frames(&mut a, end_time as i64, end as i64) as u64;
                }
            }
            end_offset = end_time.wrapping_sub(timing.times[ei]) as u32;
        }
    }
    let (mut si, mut start_offset, mut start_time);
    let wd = window_duration as u64;
    if window_duration == 0 || wd >= timing.total_duration || (ei == 0 && (end_offset as u64) < wd)
    {
        si = 0;
        start_offset = 0;
        start_time = timing.times[0];
    } else if end_offset as u64 >= wd {
        si = ei;
        start_offset = end_offset.wrapping_sub(window_duration as u32);
        start_time = end_time.wrapping_sub(wd);
    } else {
        let mut remaining = window_duration.wrapping_sub(end_offset as i64);
        si = ei - 1;
        loop {
            let d = timing.durations[si] as i64;
            if d >= remaining {
                start_offset = (d - remaining) as u32;
                start_time = timing.times[si].wrapping_add(start_offset as u64);
                break;
            }
            if si == 0 {
                start_offset = 0;
                start_time = timing.times[0];
                break;
            }
            remaining -= d;
            si -= 1;
        }
    }
    if !original_discontinuity
        || start_offset > 0
        || (si == 0 && timing.first_clip_start_offset > 0)
    {
        let base = if timing.segment_base_time == media::SEGMENT_BASE_TIME_RELATIVE {
            timing.times[si]
        } else {
            timing.segment_base_time
        };
        let delta = start_time.wrapping_sub(base);
        start_time = base.wrapping_add(
            delta.wrapping_add(conf.segment_duration).wrapping_sub(1) / conf.segment_duration
                * conf.segment_duration,
        );
        let clip_end = timing.times[si].wrapping_add(timing.durations[si] as u64);
        if start_time > timing.times[si] {
            if let Some(s) = seq {
                if let Some(d) = &s.key_frame_durations {
                    let mut a = AlignContext {
                        offset: (timing.first_time as i64).wrapping_add(s.first_key_frame_offset),
                        durations: d.clone(),
                        pos: 0,
                    };
                    start_time =
                        align_to_key_frames(&mut a, start_time as i64, clip_end as i64) as u64;
                }
            }
        }
        if start_time >= clip_end {
            si += 1;
            if si > ei {
                return Err(ERR_BAD_MAPPING.clone());
            }
            start_offset = 0;
            start_time = timing.times[si];
        } else {
            start_offset = start_time.wrapping_sub(timing.times[si]) as u32;
        }
    }
    if end_time <= start_time {
        return Err(ERR_BAD_MAPPING.clone());
    }
    Ok((
        LiveWindow {
            start_time,
            start_clip_offset: start_offset,
            start_clip_index: si as u32,
            end_time,
            end_clip_offset: end_offset,
            end_clip_index: ei as u32,
        },
        presentation_end,
        window_duration,
    ))
}
#[derive(Clone, Debug, Default)]
pub struct LiveSet {
    pub timing: media::ClipTiming,
    pub use_discontinuity: bool,
    pub original_use_discontinuity: bool,
    pub presentation_end: bool,
    pub live_window_duration: i64,
    pub initial_segment_index: u32,
    pub initial_segment_clip_relative_index: u32,
    pub initial_clip_index: u32,
    pub has_initial_clip_index: bool,
    pub sequences: Vec<SequenceInfo>,
}
pub fn get_live_window(
    conf: &Conf,
    s: &mut LiveSet,
    parse_all: bool,
    mut base_clip_index: u32,
    now: u64,
) -> Result<(ClipRangesResult, u32), Error> {
    let mut temp = s.timing.clone();
    if !s.use_discontinuity {
        temp.durations = vec![temp.total_duration as u32];
    }
    let (mut w, pres, dur) = live_window_start_end(
        conf,
        &temp,
        s.live_window_duration,
        s.presentation_end,
        s.original_use_discontinuity,
        s.sequences.first(),
        now,
    )?;
    s.presentation_end = pres;
    s.live_window_duration = dur;
    if s.use_discontinuity {
        if s.timing.segment_base_time == media::SEGMENT_BASE_TIME_RELATIVE {
            s.timing.first_segment_alignment_offset =
                w.start_clip_offset % (conf.segment_duration as u32);
            for &d in &s.timing.durations[..w.start_clip_index as usize] {
                s.initial_segment_index = s.initial_segment_index.wrapping_add(
                    (d as u64)
                        .wrapping_add(conf.segment_duration)
                        .wrapping_sub(1)
                        .wrapping_div(conf.segment_duration) as u32,
                );
            }
            s.initial_segment_clip_relative_index =
                w.start_clip_offset / (conf.segment_duration as u32);
            s.initial_segment_index = s
                .initial_segment_index
                .wrapping_add(s.initial_segment_clip_relative_index);
        } else {
            let clip = conf.segment_index_no_discontinuity(
                s.timing.times[w.start_clip_index as usize]
                    .wrapping_sub(s.timing.segment_base_time),
            );
            let initial = conf.segment_index_no_discontinuity(
                w.start_time.wrapping_sub(s.timing.segment_base_time),
            );
            s.initial_segment_clip_relative_index = initial.wrapping_sub(clip);
        }
    } else {
        let d = &s.timing.durations;
        let mut i = 0;
        while w.start_clip_offset >= d[i] {
            w.start_clip_offset -= d[i];
            w.end_clip_offset = w.end_clip_offset.wrapping_sub(d[i]);
            w.start_clip_index += 1;
            i += 1;
        }
        w.end_clip_index = w.start_clip_index;
        while w.end_clip_offset > d[i] {
            w.end_clip_offset -= d[i];
            w.end_clip_index += 1;
            i += 1;
        }
        s.initial_segment_clip_relative_index = conf
            .segment_index_no_discontinuity(w.start_time.wrapping_sub(s.timing.segment_base_time));
    }
    let r = trim_live_timing(s, w, parse_all);
    base_clip_index = base_clip_index.wrapping_add(w.start_clip_index);
    Ok((r, base_clip_index))
}
fn trim_live_timing(s: &mut LiveSet, w: LiveWindow, parse_all: bool) -> ClipRangesResult {
    let t = &mut s.timing;
    if s.use_discontinuity && s.has_initial_clip_index {
        s.initial_clip_index = s.initial_clip_index.wrapping_add(w.start_clip_index);
    }
    let start = w.start_clip_index as usize;
    let end = w.end_clip_index as usize;
    t.durations[end] = w.end_clip_offset;
    t.durations = t.durations[start..=end].to_vec();
    t.durations[0] = t.durations[0].wrapping_sub(w.start_clip_offset);
    let old = t.first_time;
    t.total_duration = t
        .durations
        .iter()
        .fold(0u64, |sum, &d| sum.wrapping_add(d as u64));
    for seq in &mut s.sequences {
        seq.first_key_frame_offset = seq
            .first_key_frame_offset
            .wrapping_sub(w.start_time.wrapping_sub(old) as i64);
    }
    t.times = t.times[start..=end].to_vec();
    t.original_first_time = t.times[0];
    if start == 0 {
        t.original_first_time = t
            .original_first_time
            .wrapping_sub(t.first_clip_start_offset);
    }
    t.times[0] = w.start_time;
    t.first_time = w.start_time;
    ClipRangesResult {
        clip_count: if parse_all {
            t.durations.len() as u32
        } else {
            1
        },
        min_clip_index: if parse_all {
            0
        } else {
            w.end_clip_index - w.start_clip_index
        },
        max_clip_index: w.end_clip_index - w.start_clip_index,
        clip_time: t.first_time,
        ..Default::default()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn timing() -> media::ClipTiming {
        media::ClipTiming {
            durations: vec![34469, 46738, 24936],
            times: vec![100000, 134469, 181207],
            original_times: vec![100000, 134469, 181207],
            segment_base_time: media::SEGMENT_BASE_TIME_RELATIVE,
            total_duration: 106143,
            first_time: 100000,
            ..Default::default()
        }
    }
    #[test]
    fn live_config_errors() {
        let mut boot = Conf {
            bootstrap_durations: vec![1000, 3000, 5000],
            ..Default::default()
        };
        boot.init_config().unwrap();
        assert!(
            live_window_start_end(&boot, &timing(), 30000, false, false, None, 200000)
                .unwrap_err()
                .is(&ERR_BAD_MAPPING)
        );
        let mut long = Conf {
            segment_duration: 9000,
            count_policy: CountPolicy::LastLong,
            ..Default::default()
        };
        long.init_config().unwrap();
        assert!(
            live_window_start_end(&long, &timing(), 30000, false, false, None, 200000)
                .unwrap_err()
                .is(&ERR_BAD_MAPPING)
        );
    }
    #[test]
    fn presentation_end_and_trim() {
        let mut c = Conf {
            segment_duration: 9000,
            ..Default::default()
        };
        c.init_config().unwrap();
        let t = timing();
        let (w, pres, duration) =
            live_window_start_end(&c, &t, 0, true, true, None, 250000).unwrap();
        assert!(pres);
        assert_eq!(duration, 0);
        assert_eq!(
            (
                w.start_clip_index,
                w.end_clip_index,
                w.start_time,
                w.end_time
            ),
            (0, 2, 100000, 206143)
        );
        let mut s = LiveSet {
            timing: t,
            use_discontinuity: true,
            original_use_discontinuity: true,
            presentation_end: true,
            live_window_duration: -30000,
            ..Default::default()
        };
        let (r, base) = get_live_window(&c, &mut s, true, 0, 250000).unwrap();
        assert!(s.presentation_end);
        assert_eq!(s.live_window_duration, 30000);
        assert_eq!(base, 1);
        assert_eq!(r.clip_count, 2);
        assert_eq!(s.timing.first_time, 179469);
        assert_eq!(s.timing.total_duration, 26674);
        assert_eq!(s.timing.durations, vec![1738, 24936]);
    }
}
