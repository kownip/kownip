//! Segment timeline planning (vod/segmenter.c).
use crate::{error::Error, media};
sentinel!(pub ERR_BAD_DATA, "segment: bad data");
sentinel!(pub ERR_BAD_REQUEST, "segment: bad request");
sentinel!(pub ERR_BAD_MAPPING, "segment: bad mapping");
sentinel!(pub ERR_FALLBACK_ESTIMATE, "segment: falls back to estimate");
pub const INVALID_SEGMENT_COUNT: u32 = u32::MAX;
pub const INVALID_CLIP_INDEX: u32 = u32::MAX;
pub const MAX_SEGMENT_COUNT: u32 = 100000;
pub const MAX_CLIPS_PER_REQUEST: usize = 16;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CountPolicy {
    #[default]
    LastShort,
    LastLong,
    LastRounded,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DurationsMode {
    #[default]
    Estimate,
    Accurate,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DurationPolicy {
    #[default]
    Max,
    Min,
}
#[derive(Clone, Debug)]
pub struct Conf {
    pub segment_duration: u64,
    pub bootstrap_durations: Vec<u32>,
    pub align: bool,
    pub count_policy: CountPolicy,
    pub durations_mode: DurationsMode,
    pub manifest_duration_policy: DurationPolicy,
    pub gop_look_behind: u64,
    pub gop_look_ahead: u64,
    pub parse_flags: u32,
    pub bootstrap_count: u32,
    pub bootstrap_start: Vec<u32>,
    pub bootstrap_mid: Vec<u32>,
    pub bootstrap_end: Vec<u32>,
    pub max_segment_duration: u32,
    pub max_bootstrap_segment_duration: u32,
    pub bootstrap_total: u32,
}
impl Default for Conf {
    fn default() -> Self {
        Self {
            segment_duration: 10000,
            bootstrap_durations: vec![],
            align: false,
            count_policy: CountPolicy::LastShort,
            durations_mode: DurationsMode::Estimate,
            manifest_duration_policy: DurationPolicy::Max,
            gop_look_behind: 10000,
            gop_look_ahead: 1000,
            parse_flags: 0,
            bootstrap_count: 0,
            bootstrap_start: vec![],
            bootstrap_mid: vec![],
            bootstrap_end: vec![],
            max_segment_duration: 0,
            max_bootstrap_segment_duration: 0,
            bootstrap_total: 0,
        }
    }
}
impl media::SegmenterConf for Conf {
    fn align_to_key_frames(&self) -> bool {
        self.align
    }
    fn parse_type(&self) -> u32 {
        self.parse_flags
    }
}
impl Conf {
    pub fn init_config(&mut self) -> Result<(), Error> {
        if self.segment_duration < media::MIN_SEGMENT_DURATION as u64
            || self.segment_duration > media::MAX_SEGMENT_DURATION as u64
        {
            return Err(ERR_BAD_DATA.clone());
        }
        self.parse_flags = if self.durations_mode == DurationsMode::Accurate {
            media::PARSE_FLAG_FRAMES_DURATION
                | if self.align {
                    media::PARSE_FLAG_FRAMES_IS_KEY
                } else {
                    0
                }
        } else {
            0
        };
        self.max_bootstrap_segment_duration = 0;
        if self.bootstrap_durations.is_empty() {
            self.max_segment_duration = self.segment_duration as u32;
            self.bootstrap_count = 0;
            self.bootstrap_start.clear();
            self.bootstrap_mid.clear();
            self.bootstrap_end.clear();
            self.bootstrap_total = 0;
            return Ok(());
        }
        self.bootstrap_count = self.bootstrap_durations.len() as u32;
        self.bootstrap_start = vec![0; self.bootstrap_durations.len()];
        self.bootstrap_mid = self.bootstrap_start.clone();
        self.bootstrap_end = self.bootstrap_start.clone();
        let mut pos = 0u32;
        for (i, &d) in self.bootstrap_durations.iter().enumerate() {
            if d < media::MIN_SEGMENT_DURATION {
                return Err(ERR_BAD_DATA.clone());
            }
            self.bootstrap_start[i] = pos;
            self.bootstrap_mid[i] = pos.wrapping_add(d / 2);
            pos = pos.wrapping_add(d);
            self.bootstrap_end[i] = pos;
            self.max_bootstrap_segment_duration = self.max_bootstrap_segment_duration.max(d);
        }
        self.max_segment_duration =
            (self.segment_duration as u32).max(self.max_bootstrap_segment_duration);
        self.bootstrap_total = pos;
        Ok(())
    }
    pub fn segment_count(&self, mut duration: u64) -> u32 {
        if duration == 0 {
            return 0;
        }
        let after = if self.count_policy == CountPolicy::LastShort {
            duration > self.bootstrap_total as u64
        } else {
            duration >= self.bootstrap_total as u64
        };
        if after {
            duration -= self.bootstrap_total as u64;
            if duration
                > self.segment_duration.wrapping_mul(
                    (INVALID_SEGMENT_COUNT as u64)
                        .wrapping_sub(self.bootstrap_count as u64)
                        .wrapping_sub(2),
                )
            {
                return INVALID_SEGMENT_COUNT;
            }
            let n = match self.count_policy {
                CountPolicy::LastShort => {
                    duration.wrapping_add(self.segment_duration).wrapping_sub(1)
                        / self.segment_duration
                }
                CountPolicy::LastLong => duration / self.segment_duration,
                CountPolicy::LastRounded => {
                    duration.wrapping_add(self.segment_duration / 2) / self.segment_duration
                }
            };
            let r = self.bootstrap_count.wrapping_add(n as u32);
            return if self.count_policy == CountPolicy::LastShort {
                r
            } else {
                r.max(1)
            };
        }
        let mut n = 1;
        while n < self.bootstrap_count {
            let i = n as usize;
            let next = match self.count_policy {
                CountPolicy::LastShort => duration > self.bootstrap_start[i] as u64,
                CountPolicy::LastLong => duration >= self.bootstrap_end[i] as u64,
                CountPolicy::LastRounded => duration >= self.bootstrap_mid[i] as u64,
            };
            if !next {
                break;
            }
            n += 1;
        }
        n
    }
    pub fn start_offset(&self, index: u32) -> u64 {
        if index < self.bootstrap_count {
            self.bootstrap_start[index as usize] as u64
        } else {
            (self.bootstrap_total as u64)
                .wrapping_add((index - self.bootstrap_count) as u64 * self.segment_duration)
        }
    }
    pub fn end_offset(&self, index: u32) -> u64 {
        if index < self.bootstrap_count {
            self.bootstrap_end[index as usize] as u64
        } else {
            (self.bootstrap_total as u64).wrapping_add(
                index.wrapping_sub(self.bootstrap_count).wrapping_add(1) as u64
                    * self.segment_duration,
            )
        }
    }
    pub fn start_end_offsets(&self, index: u32) -> (u64, u64) {
        if index < self.bootstrap_count {
            (
                self.bootstrap_start[index as usize] as u64,
                self.bootstrap_end[index as usize] as u64,
            )
        } else {
            let start = self.start_offset(index);
            (start, start.wrapping_add(self.segment_duration))
        }
    }
    pub fn segment_index_no_discontinuity(&self, time: u64) -> u32 {
        if time >= self.bootstrap_total as u64 {
            return self.bootstrap_count.wrapping_add(
                ((time - self.bootstrap_total as u64) / self.segment_duration) as u32,
            );
        }
        let mut n = 0;
        while time >= self.bootstrap_end[n] as u64 {
            n += 1;
        }
        n as u32
    }
}
#[derive(Clone, Debug, Default)]
pub struct AlignContext {
    pub offset: i64,
    pub durations: Vec<u32>,
    pub pos: usize,
}
pub fn align_to_key_frames(ctx: &mut AlignContext, offset: i64, limit: i64) -> i64 {
    while ctx.offset < offset {
        if ctx.pos >= ctx.durations.len() {
            return limit;
        }
        ctx.offset = ctx.offset.wrapping_add(ctx.durations[ctx.pos] as i64);
        ctx.pos += 1;
        if ctx.offset >= limit {
            return limit;
        }
    }
    ctx.offset.min(limit)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn conf(d: u64, boots: &[u32]) -> Conf {
        let mut c = Conf {
            segment_duration: d,
            bootstrap_durations: boots.to_vec(),
            ..Default::default()
        };
        c.init_config().unwrap();
        c
    }
    #[test]
    fn config_validation_bootstrap_and_flags() {
        for d in [499, 600001, 0] {
            let mut c = Conf {
                segment_duration: d,
                ..Default::default()
            };
            assert!(c.init_config().is_err());
        }
        for d in [500, 9000, 600000] {
            let c = conf(d, &[]);
            assert_eq!((c.max_segment_duration, c.bootstrap_count), (d as u32, 0));
        }
        let c = conf(10000, &[1000, 3000, 5000]);
        assert_eq!(c.bootstrap_total, 9000);
        assert_eq!(c.bootstrap_start, [0, 1000, 4000]);
        assert_eq!(c.bootstrap_mid, [500, 2500, 6500]);
        assert_eq!(c.bootstrap_end, [1000, 4000, 9000]);
        assert_eq!(
            (c.max_bootstrap_segment_duration, c.max_segment_duration),
            (5000, 10000)
        );
        assert_eq!(conf(10000, &[700000]).max_segment_duration, 700000);
        assert!(Conf {
            bootstrap_durations: vec![400],
            ..Default::default()
        }
        .init_config()
        .is_err());
        for (mode, align, want) in [
            (DurationsMode::Estimate, false, 0),
            (
                DurationsMode::Accurate,
                false,
                media::PARSE_FLAG_FRAMES_DURATION,
            ),
            (
                DurationsMode::Accurate,
                true,
                media::PARSE_FLAG_FRAMES_DURATION | media::PARSE_FLAG_FRAMES_IS_KEY,
            ),
        ] {
            let mut c = Conf {
                durations_mode: mode,
                align,
                ..Default::default()
            };
            c.init_config().unwrap();
            assert_eq!(c.parse_flags, want);
        }
    }
    #[test]
    fn counts_and_boundaries() {
        let policies = [
            CountPolicy::LastShort,
            CountPolicy::LastLong,
            CountPolicy::LastRounded,
        ];
        let mut c = conf(10000, &[]);
        for (d, want) in [
            (33000, [4, 3, 3]),
            (38000, [4, 3, 4]),
            (0, [0, 0, 0]),
            (10000, [1, 1, 1]),
            (10001, [2, 1, 1]),
            (15000, [2, 1, 2]),
        ] {
            for (p, n) in policies.iter().zip(want) {
                c.count_policy = *p;
                assert_eq!(c.segment_count(d), n);
            }
        }
        c = conf(10000, &[1000, 3000, 5000]);
        for (d, want) in [
            (1000, [1, 1, 1]),
            (1001, [2, 1, 1]),
            (4000, [2, 2, 2]),
            (8999, [3, 2, 3]),
            (9000, [3, 3, 3]),
            (9001, [4, 3, 3]),
            (34469, [6, 5, 6]),
        ] {
            for (p, n) in policies.iter().zip(want) {
                c.count_policy = *p;
                assert_eq!(c.segment_count(d), n);
            }
        }
        for (i, (s, e)) in [
            (0, 1000),
            (1000, 4000),
            (4000, 9000),
            (9000, 19000),
            (19000, 29000),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!((c.start_offset(i as u32), c.end_offset(i as u32)), (s, e));
        }
        assert_eq!(conf(9000, &[]).start_end_offsets(2), (18000, 27000));
        for (tm, n) in [
            (0, 0),
            (999, 0),
            (1000, 1),
            (3999, 1),
            (4000, 2),
            (8999, 2),
            (9000, 3),
            (19000, 4),
        ] {
            assert_eq!(c.segment_index_no_discontinuity(tm), n);
        }
        let plain = conf(9000, &[]);
        for (tm, n) in [(0, 0), (8999, 0), (9000, 1), (27000, 3)] {
            assert_eq!(plain.segment_index_no_discontinuity(tm), n);
        }
    }
    #[test]
    fn align_key_frames() {
        let d = vec![500, 1000, 3000, 5000];
        let mut c = AlignContext {
            offset: 9500,
            durations: d.clone(),
            pos: 4,
        };
        assert_eq!(align_to_key_frames(&mut c, 9000, 1 << 62), 9500);
        for (offset, limit, want) in [
            (9000, 1 << 62, 9500),
            (4500, 1 << 62, 4500),
            (9000, 6000, 6000),
            (1 << 40, 34469, 34469),
        ] {
            let mut c = AlignContext {
                durations: d.clone(),
                ..Default::default()
            };
            assert_eq!(align_to_key_frames(&mut c, offset, limit), want);
        }
        let mut c = AlignContext {
            durations: d,
            ..Default::default()
        };
        align_to_key_frames(&mut c, 1000, 1 << 62);
        assert_eq!(align_to_key_frames(&mut c, 4000, 1 << 62), 4500);
    }
}
mod ranges;
pub use ranges::*;
mod durations;
pub use durations::*;
mod live;
pub use live::*;
#[cfg(test)]
mod matrix_tests;
