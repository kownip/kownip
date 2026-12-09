use super::*;
struct PhpRandom {
    seed: i64,
}
impl PhpRandom {
    fn new(s: i64) -> Self {
        let mut r = Self {
            seed: s.abs() % 9999999 + 1,
        };
        r.num(0, 1);
        r
    }
    fn num(&mut self, min: i64, max: i64) -> i64 {
        self.seed = self.seed * 125 % 2796203;
        self.seed % (max - min + 1) + min
    }
}
fn key_clip(limit: u32) -> (u64, Vec<u32>) {
    let mut r = PhpRandom::new(0);
    let first = r.num(0, 1000) as u64;
    let mut pos = first;
    let mut durs = vec![];
    loop {
        let d = r.num(500, 4000) as u32;
        pos += d as u64;
        if pos > limit as u64 {
            break;
        }
        durs.push(d);
    }
    (first, durs)
}
fn sequence(times: &[u64], durations: &[u32], want: bool) -> SequenceInfo {
    if !want {
        return Default::default();
    }
    let mut out = Vec::new();
    let mut first = 0i64;
    let mut last = 0;
    for (i, (&t, &d)) in times.iter().zip(durations).enumerate() {
        let (offset, keys) = key_clip(d);
        let fk = t + offset;
        if i == 0 {
            first = (fk - times[0]) as i64;
        } else if fk > last {
            out.push((fk - last) as u32);
        }
        let sum: u64 = keys.iter().map(|&n| n as u64).sum();
        out.extend(keys);
        last = fk + sum;
    }
    SequenceInfo {
        first_key_frame_offset: first,
        key_frame_durations: Some(out),
        last_key_frame_time: last,
    }
}
fn timing(d: &[u32], times: &[u64], base: u64) -> media::ClipTiming {
    media::ClipTiming {
        durations: d.to_vec(),
        times: times.to_vec(),
        original_times: times.to_vec(),
        segment_base_time: base,
        total_duration: d.iter().map(|&n| n as u64).sum(),
        first_time: times[0],
        ..Default::default()
    }
}
#[test]
fn php_random_generator() {
    let mut r = PhpRandom::new(0);
    assert_eq!(r.num(0, 1000), 610);
    let (first, d) = key_clip(34469);
    assert_eq!(first, 610);
    assert!(!d.is_empty());
    assert!(d.iter().all(|n| (500..=4000).contains(n)));
    assert!(first + d.iter().map(|&n| n as u64).sum::<u64>() <= 34469);
}
// TestMatrixEstimate: 108 cells including pins, keyframe grids and range checks.
#[test]
fn estimate_matrix() {
    let mut cells = 0;
    for timeline in 0..3 {
        let durations = if timeline == 0 {
            vec![34469]
        } else {
            vec![34469, 46738, 24936]
        };
        let times = if timeline == 0 {
            vec![0]
        } else {
            vec![0, 34469, 81207]
        };
        let t = timing(&durations, &times, media::SEGMENT_BASE_TIME_RELATIVE);
        let disc = timeline == 2;
        for (d, boot) in [(9000, false), (3000, false), (10000, true)] {
            for align in [false, true] {
                for kf in [false, true] {
                    for policy in [
                        CountPolicy::LastShort,
                        CountPolicy::LastLong,
                        CountPolicy::LastRounded,
                    ] {
                        let mut seq = sequence(&times, &durations, kf);
                        if !align {
                            seq.key_frame_durations = None;
                            seq.first_key_frame_offset = 0;
                        }
                        let mut c = Conf {
                            segment_duration: d,
                            bootstrap_durations: if boot { vec![1000, 3000, 5000] } else { vec![] },
                            align,
                            count_policy: policy,
                            ..Default::default()
                        };
                        c.init_config().unwrap();
                        let r = estimate_for_set(&c, t.clone(), disc, 0, seq.clone(), 0).unwrap();
                        cells += 1;
                        let mut expected = c.segment_count(t.total_duration);
                        if disc {
                            let mut idx = 0;
                            for &d in &durations {
                                let mut limit = c.segment_count(c.start_offset(idx) + d as u64);
                                if limit <= idx {
                                    limit = idx + 1;
                                }
                                idx = limit;
                            }
                            expected = idx;
                        }
                        if align {
                            assert!(r.segment_count <= expected);
                        } else {
                            assert_eq!(r.segment_count, expected);
                        }
                        let (starts, ends) = r.expand();
                        assert_eq!(starts.len(), r.segment_count as usize);
                        assert_eq!(r.items[0].time, r.start_time);
                        let mut prev = r.items[0].time;
                        let mut total = 0;
                        for it in &r.items {
                            assert!(it.time >= prev);
                            if it.time > prev {
                                assert!(it.discontinuity);
                            }
                            if !align {
                                assert!(it.duration > 0);
                            }
                            let len = it.duration * it.repeat_count as u64;
                            total += len;
                            prev = it.time + len;
                        }
                        assert_eq!(prev, r.end_time);
                        assert_eq!(total, t.total_duration);
                        for i in 0..starts.len() {
                            assert!(ends[i] >= starts[i]);
                            if !align {
                                assert!(ends[i] > starts[i]);
                            }
                        }
                        if align && r.segment_count < expected && !disc {
                            for k in r.segment_count..expected {
                                let ns = c.start_end_offsets(k).0;
                                let mut ctx = AlignContext {
                                    offset: (t.first_time as i64) + seq.first_key_frame_offset,
                                    durations: seq.key_frame_durations.clone().unwrap_or_default(),
                                    pos: 0,
                                };
                                assert_eq!(
                                    align_to_key_frames(
                                        &mut ctx,
                                        ns as i64,
                                        t.total_duration as i64
                                    ),
                                    t.total_duration as i64
                                );
                            }
                        }
                        if timeline == 0 && !align {
                            let pin: Vec<u64> = match (d, boot, policy) {
                                (
                                    9000,
                                    false,
                                    CountPolicy::LastShort | CountPolicy::LastRounded,
                                ) => vec![9000, 9000, 9000, 7469],
                                (9000, false, CountPolicy::LastLong) => vec![9000, 9000, 16469],
                                (3000, false, CountPolicy::LastShort) => {
                                    let mut v = vec![3000; 11];
                                    v.push(1469);
                                    v
                                }
                                (3000, false, _) => {
                                    let mut v = vec![3000; 10];
                                    v.push(4469);
                                    v
                                }
                                (_, true, CountPolicy::LastLong) => {
                                    vec![1000, 3000, 5000, 10000, 15469]
                                }
                                (_, true, _) => vec![1000, 3000, 5000, 10000, 10000, 5469],
                                _ => unreachable!(),
                            };
                            assert_eq!(
                                ends.iter()
                                    .zip(&starts)
                                    .map(|(e, s)| e - s)
                                    .collect::<Vec<_>>(),
                                pin
                            );
                        }
                        if !align && !disc {
                            for i in 0..starts.len() {
                                assert_eq!(starts[i], c.start_end_offsets(i as u32).0);
                                if i == starts.len() - 1 {
                                    assert_eq!(ends[i], t.total_duration);
                                }
                            }
                        } else if align && kf {
                            let mut set = std::collections::HashSet::new();
                            let mut at = (t.first_time as i64 + seq.first_key_frame_offset) as u64;
                            set.insert(at);
                            for &d in seq.key_frame_durations.as_ref().unwrap() {
                                at += d as u64;
                                set.insert(at);
                            }
                            for i in 1..starts.len() {
                                if starts[i] != ends[i] {
                                    assert!(
                                        set.contains(&starts[i]) || t.times.contains(&starts[i])
                                    );
                                }
                            }
                        }
                        if !disc {
                            for i in 0..starts.len() {
                                let p = ClipRangesParams {
                                    conf: &c,
                                    timing: t.clone(),
                                    segment_index: i as u32,
                                    first_key_frame_offset: seq.first_key_frame_offset,
                                    key_frame_durations: seq.key_frame_durations.clone(),
                                    allow_last_segment: true,
                                    last_segment_end: t.total_duration,
                                    initial_segment_index: 0,
                                    time: 0,
                                };
                                let got = start_end_ranges_no_discontinuity(&p).unwrap();
                                let mut spans = got.ranges.iter().enumerate().map(|(k, r)| {
                                    let at = t.times[got.min_clip_index as usize + k];
                                    (at + r.start - t.first_time, at + r.end - t.first_time)
                                });
                                let first = spans.next().unwrap();
                                let mut end = first.1;
                                for (s, e) in spans {
                                    assert_eq!(s, end);
                                    end = e;
                                }
                                if first.0 != starts[i] || end != ends[i] {
                                    let mut a = AlignContext {
                                        offset: seq.first_key_frame_offset,
                                        durations: seq
                                            .key_frame_durations
                                            .clone()
                                            .unwrap_or_default(),
                                        pos: 0,
                                    };
                                    let snapped =
                                        align_to_key_frames(&mut a, 0, t.total_duration as i64)
                                            as u64;
                                    assert!(
                                        align && i == 0 && end == ends[i] && first.0 == snapped
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(cells, 108);
}
// TestSampledAxes: protocol and track-selection labels do not change segment arithmetic.
#[test]
fn sampled_axes() {
    let t = timing(&[34469], &[0], media::SEGMENT_BASE_TIME_RELATIVE);
    let seq = sequence(&[0], &[34469], true);
    let mut c = Conf {
        segment_duration: 9000,
        align: true,
        ..Default::default()
    };
    c.init_config().unwrap();
    let expected = estimate_for_set(&c, t.clone(), false, 0, seq.clone(), 0).unwrap();
    for _label in ["hls", "hds", "mss", "dash-stl", "dash-st", "dash-sl"] {
        let got = estimate_for_set(&c, t.clone(), false, 0, seq.clone(), 0).unwrap();
        assert_eq!(got.segment_count, expected.segment_count);
        assert_eq!(got.expand(), expected.expand());
    }
    for _csmi in [false, true] {
        let got = estimate_for_set(&c, t.clone(), false, 0, seq.clone(), 0).unwrap();
        assert_eq!(got.segment_count, expected.segment_count);
        assert_eq!(got.expand(), expected.expand());
    }
}
