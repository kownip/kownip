use super::pick::{candidate_times, pick, Candidate, Fit, Rect, Reject};
use super::sample::parse_ppm;

const W: usize = 160;
const H: usize = 90;

fn frame(at_ms: i64, f: impl Fn(usize, usize) -> [u8; 3]) -> Candidate {
    let mut rgb = Vec::with_capacity(W * H * 3);
    for y in 0..H {
        for x in 0..W {
            rgb.extend(f(x, y));
        }
    }
    Candidate {
        at_ms,
        width: W,
        height: H,
        rgb,
    }
}

/// A fixed pseudo-random value per pixel and seed.
fn noise(x: usize, y: usize, seed: u64) -> u8 {
    let mut v = (x as u64 * 73_856_093) ^ (y as u64 * 19_349_663) ^ seed.wrapping_mul(83_492_791);
    v ^= v >> 13;
    v = v.wrapping_mul(0x5bd1_e995);
    v ^= v >> 15;
    (v & 0xff) as u8
}

/// A sharp, colourful frame.
fn busy(at_ms: i64, seed: u64) -> Candidate {
    frame(at_ms, move |x, y| {
        [
            noise(x, y, seed),
            noise(x, y, seed + 1) / 2 + 60,
            noise(x, y, seed + 2) / 3 + 40,
        ]
    })
}

/// A smooth colour gradient: enough spread, almost no detail.
fn soft(at_ms: i64) -> Candidate {
    frame(at_ms, |x, y| {
        [(x * 255 / W) as u8, (y * 255 / H) as u8, 120]
    })
}

fn grey(at_ms: i64, v: u8) -> Candidate {
    frame(at_ms, move |_, _| [v, v, v])
}

#[test]
fn black_blown_and_flat_frames_are_rejected() {
    let p = pick(&[grey(0, 5), grey(1, 250), grey(2, 128), busy(3, 1)]);
    let rejects: Vec<_> = p.scored.iter().map(|s| s.reject).collect();
    assert_eq!(
        rejects,
        [
            Some(Reject::Black),
            Some(Reject::Blown),
            Some(Reject::Flat),
            None
        ]
    );
    assert_eq!(p.winner, Some(3));
    assert!(!p.fallback);
}

#[test]
fn white_text_on_black_is_a_card() {
    // Two lines of white "letters" on black: dark, sharp, no colour.
    let card = frame(0, |x, y| {
        let letter = ((20..40).contains(&y) || (50..70).contains(&y))
            && x % 12 < 5
            && (20..140).contains(&x);
        if letter {
            [240, 240, 240]
        } else {
            [8, 8, 8]
        }
    });
    let p = pick(&[card, busy(1, 7)]);
    assert_eq!(p.scored[0].reject, Some(Reject::Card));
    assert_eq!(p.winner, Some(1));
}

#[test]
fn a_frame_much_blurrier_than_the_rest_is_rejected() {
    let p = pick(&[busy(0, 1), soft(1), busy(2, 2), busy(3, 3)]);
    assert_eq!(p.scored[1].reject, Some(Reject::Blurry));
    assert!(p.winner.is_some_and(|w| w != 1));
}

#[test]
fn scores_are_ranks_within_the_file() {
    let p = pick(&[busy(0, 1), busy(1, 2), busy(2, 3)]);
    for s in &p.scored {
        let score = s.score.expect("usable frames are scored");
        assert!((0.0..=1.0).contains(&score), "{score}");
    }
    let best = p.scored[p.winner.unwrap()].score.unwrap();
    assert!(p.scored.iter().all(|s| s.score.unwrap() <= best));
}

#[test]
fn equal_frames_pick_the_earliest_and_the_pick_is_stable() {
    let cands = [busy(0, 9), busy(1, 9), busy(2, 9)];
    let a = pick(&cands);
    assert_eq!(a.winner, Some(0));
    assert_eq!(a, pick(&cands));
}

#[test]
fn letterbox_bars_are_left_out_of_the_picture_area() {
    let boxed = |at, seed| {
        frame(at, move |x, y| {
            if !(12..H - 12).contains(&y) {
                [0, 0, 0]
            } else {
                [
                    noise(x, y, seed),
                    noise(x, y, seed + 1),
                    noise(x, y, seed + 2),
                ]
            }
        })
    };
    let p = pick(&[boxed(0, 1), boxed(1, 2), boxed(2, 3)]);
    assert_eq!(
        p.area,
        Rect {
            x: 0,
            y: 12,
            w: W,
            h: H - 24
        }
    );
}

#[test]
fn the_crop_follows_the_detail() {
    // Flat grey with a busy patch in the right quarter.
    let patch = |at, seed| {
        frame(at, move |x, y| {
            if x >= 120 {
                [
                    noise(x, y, seed),
                    noise(x, y, seed + 1),
                    noise(x, y, seed + 2),
                ]
            } else {
                [90, 110, 130]
            }
        })
    };
    let p = pick(&[patch(0, 1), patch(1, 2)]);
    let Some(Fit::Crop(r)) = p.fit else {
        panic!("expected a crop, got {:?}", p.fit);
    };
    assert_eq!((r.w, r.h), (60, 90));
    assert!(r.x <= 120 && r.x + r.w >= 155, "{r:?}");
    assert!(p.coverage > 0.9, "{}", p.coverage);
}

#[test]
fn detail_spread_over_a_wide_frame_gets_a_fill() {
    let p = pick(&[busy(0, 1), busy(1, 2)]);
    assert_eq!(p.fit, Some(Fit::Fill));
    assert!(p.coverage < 0.55, "{}", p.coverage);
}

#[test]
fn a_tall_frame_is_cropped_along_its_height() {
    let tall = |at, seed| {
        let (w, h) = (90, 160);
        let mut rgb = Vec::new();
        for y in 0..h {
            for x in 0..w {
                rgb.extend([
                    noise(x, y, seed),
                    noise(x, y, seed + 1),
                    noise(x, y, seed + 2),
                ]);
            }
        }
        Candidate {
            at_ms: at,
            width: w,
            height: h,
            rgb,
        }
    };
    let p = pick(&[tall(0, 1), tall(1, 2)]);
    let Some(Fit::Crop(r)) = p.fit else {
        panic!("expected a crop, got {:?}", p.fit);
    };
    assert_eq!((r.w, r.h), (90, 135));
}

#[test]
fn nothing_usable_falls_back_to_the_sharpest_frame_that_is_not_black() {
    let p = pick(&[grey(0, 0), grey(1, 128), grey(2, 3)]);
    assert_eq!(p.winner, Some(1));
    assert!(p.fallback);
    assert_eq!(pick(&[grey(0, 0), grey(1, 2)]).winner, None);
    assert_eq!(pick(&[]).winner, None);
}

#[test]
fn candidates_spread_over_the_body_of_the_file() {
    let ts = candidate_times(100_000, 4, &[]);
    assert_eq!(ts, [17_000, 35_000, 53_000, 71_000]);
    assert!(candidate_times(0, 4, &[]).is_empty());
}

#[test]
fn candidates_skip_intro_and_credits_spans() {
    // 35 s falls inside the span and moves to its end.
    let ts = candidate_times(100_000, 4, &[(30_000, 40_000), (70_000, 100_000)]);
    assert_eq!(ts, [17_000, 40_000, 53_000]);
}

#[test]
fn a_ppm_frame_is_read_from_its_header() {
    let mut ppm = b"P6\n3 2\n255\n".to_vec();
    ppm.extend((0..18).map(|v| v as u8));
    let c = parse_ppm(7, &ppm).expect("ppm");
    assert_eq!((c.at_ms, c.width, c.height, c.rgb.len()), (7, 3, 2, 18));
    assert_eq!(c.rgb[17], 17);
    // A short body, another format or depth is no frame.
    assert!(parse_ppm(0, &ppm[..ppm.len() - 1]).is_none());
    assert!(parse_ppm(0, b"P5\n1 1\n255\n\x00").is_none());
    assert!(parse_ppm(0, b"P6\n1 1\n65535\n\x00\x00\x00\x00\x00\x00").is_none());
    assert!(parse_ppm(0, b"").is_none());
}

#[test]
fn a_dark_muted_scene_is_not_a_card() {
    // Low-key light: mostly near black, grey, a lit strip in the middle.
    let scene = |at, seed| {
        frame(at, move |x, y| {
            let base = 10 + ((x * 7 + y * 13 + seed as usize) % 12) as u8;
            // Bright speck rows keep the dark sides from reading as bars.
            let v = match (y % 10, (70..90).contains(&x)) {
                (0, _) => 230,
                (_, true) => base + 80,
                _ => base,
            };
            [v, v, v + 4]
        })
    };
    let p = pick(&[scene(0, 1), scene(1, 2)]);
    let m = &p.scored[0].measures;
    assert!(
        m.dark > 0.6 && m.colour < 12.0,
        "dark and muted like a card: {m:?}"
    );
    for s in &p.scored {
        assert_ne!(s.reject, Some(Reject::Card), "{:?}", s.measures);
    }
    assert!(p.winner.is_some() && !p.fallback);
}
