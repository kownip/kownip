use super::align::{self, align};
use super::extract::{self, features};
use super::snap::{self, snap, Edge};
use super::*;

/// A small deterministic generator (xorshift64).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn prints(&mut self, n: usize) -> Vec<u32> {
        (0..n).map(|_| self.next() as u32).collect()
    }

    /// `v`, or in about one item of three `v` with up to `bits` random bits
    /// flipped: like a second encode, where most items still match exactly.
    fn noisy(&mut self, v: u32, bits: u32) -> u32 {
        if !self.next().is_multiple_of(3) {
            return v;
        }
        (0..bits).fold(v, |v, _| v ^ (1 << (self.next() % 32)))
    }
}

fn ms_items(ms: i64) -> usize {
    (ms as f64 / item_ms()).round() as usize
}

#[test]
fn windows_cover_the_start_and_the_tail() {
    let [intro, end] = windows(2_700_000);
    assert_eq!((intro.start_ms, intro.len_ms), (0, 600_000));
    assert_eq!((end.start_ms, end.len_ms), (2_400_000, 300_000));
    let [intro, end] = windows(1_320_000);
    assert_eq!(intro.len_ms, 330_000);
    assert_eq!((end.start_ms, end.len_ms), (1_020_000, 300_000));
    let [_, end] = windows(7_200_000);
    assert_eq!((end.start_ms, end.len_ms), (6_600_000, 600_000));
}

#[test]
fn features_round_trip_as_bytes() {
    let f = Features {
        window: windows(2_700_000)[1],
        prints: vec![1, u32::MAX, 3],
        loudness: vec![-100, -3, 0],
        frames: vec![Frame {
            hash: u64::MAX - 1,
            luma: 12,
            peak: 200,
            dark: 7,
            score: 9,
        }],
        scorer: "credits-cnn-v1".to_string(),
    };
    let b = f.to_bytes();
    assert_eq!(Features::from_bytes(&b), Some(f));
    assert_eq!(Features::from_bytes(&b[..b.len() - 1]), None);
    assert_eq!(Features::from_bytes(b"nope"), None);
}

#[test]
fn align_finds_a_shared_run_at_different_offsets() {
    let mut rng = Rng(7);
    let shared = rng.prints(400);
    let mut a = rng.prints(100);
    a.extend(shared.iter().map(|v| rng.noisy(*v, 3)));
    a.extend(rng.prints(300));
    let mut b = rng.prints(250);
    b.extend(shared.iter().map(|v| rng.noisy(*v, 3)));
    b.extend(rng.prints(50));

    let m = align(&a, &b, &align::Params::default()).expect("a match");
    assert!(
        m.a.0.abs_diff(100) <= 2 && m.a.1.abs_diff(500) <= 2,
        "{m:?}"
    );
    assert!(
        m.b.0.abs_diff(250) <= 2 && m.b.1.abs_diff(650) <= 2,
        "{m:?}"
    );
}

#[test]
fn align_finds_nothing_in_unrelated_audio() {
    let mut rng = Rng(11);
    let (a, b) = (rng.prints(2_000), rng.prints(2_000));
    assert_eq!(align(&a, &b, &align::Params::default()), None);
    assert_eq!(align(&[], &b, &align::Params::default()), None);
}

#[test]
fn partners_are_the_nearest_episodes() {
    assert_eq!(partners(0, 5, 3), vec![1, 2, 3]);
    assert_eq!(partners(2, 5, 3), vec![3, 1, 4]);
    assert_eq!(partners(4, 5, 8), vec![3, 2, 1, 0]);
    assert!(partners(0, 1, 8).is_empty());
}

#[test]
fn consensus_takes_the_most_supported_span() {
    let spans = [(100, 400), (102, 401), (99, 398), (10, 900)];
    assert_eq!(consensus(&spans, 5), Some((100, 400, 3)));
    assert_eq!(consensus(&[], 5), None);
}

fn silent_features(window: Window, quiet: &[(i64, i64)]) -> Features {
    let steps = (window.len_ms / LOUDNESS_STEP_MS) as usize;
    let loudness = (0..steps)
        .map(|i| {
            let t = window.start_ms + i as i64 * LOUDNESS_STEP_MS;
            if quiet.iter().any(|&(s, e)| (s..e).contains(&t)) {
                -90
            } else {
                -20
            }
        })
        .collect();
    Features {
        window,
        prints: Vec::new(),
        loudness,
        frames: Vec::new(),
        scorer: String::new(),
    }
}

#[test]
fn snap_moves_edges_to_silence() {
    let w = Window {
        kind: WindowKind::Intro,
        start_ms: 0,
        len_ms: 300_000,
    };
    let f = silent_features(w, &[(10_000, 11_000), (70_000, 70_500)]);
    assert_eq!(snap::silences(&f), vec![(10_000, 11_000), (70_000, 70_500)]);
    // A start snaps to where the silence ends, within 2 s outward.
    assert_eq!(snap(&f, 12_500, Edge::Start, 5_000, 2_000), 11_000);
    // An end snaps to where the silence begins, within 5 s inward.
    assert_eq!(snap(&f, 73_000, Edge::End, 5_000, 2_000), 70_000);
    // Too far: unchanged.
    assert_eq!(snap(&f, 40_000, Edge::End, 5_000, 2_000), 40_000);
    // 200 ms of quiet is not a boundary.
    let short = silent_features(w, &[(20_000, 20_200)]);
    assert!(snap::silences(&short).is_empty());
}

#[test]
fn features_from_raw_data() {
    let w = windows(2_700_000)[0];
    // One second of silence, then a 440 Hz tone, at 11025 Hz.
    let mut pcm = vec![0i16; SAMPLE_RATE as usize];
    pcm.extend((0..SAMPLE_RATE as usize * 4).map(|i| {
        let t = i as f64 / f64::from(SAMPLE_RATE);
        ((t * 440.0 * std::f64::consts::TAU).sin() * 8_000.0) as i16
    }));
    // Two thumbnails: black, then a left-to-right ramp.
    let mut gray = vec![0u8; 72];
    gray.extend((0..72).map(|i| (255 - (i % 9) * 25) as u8));
    // Their bigger frames: all black, then a quarter dark.
    let mut stats = vec![0u8; STATS_W * STATS_H];
    stats.extend((0..STATS_W * STATS_H).map(|i| if i % 4 == 0 { 10 } else { 200 }));
    let mut f = features(w, &pcm, &gray, &stats);
    assert_eq!(f.scorer, "");
    // A scorer fills each frame's score and names itself.
    extract::apply_scores(&mut f, &score::testing::DarkScorer, &stats);
    assert_eq!(f.scorer, "test-dark-v1");
    assert_eq!((f.frames[0].score, f.frames[1].score), (255, 63));
    assert_eq!(f.frames[0].dark, 255);
    assert_eq!(f.frames[1].dark, 63);
    assert_eq!(f.loudness.len(), 50);
    assert_eq!(f.loudness[0], -100);
    assert!((-15..=-10).contains(&f.loudness[20]), "{}", f.loudness[20]);
    assert!(!f.prints.is_empty());
    assert_eq!(f.frames.len(), 2);
    assert!(f.frames[0].is_black());
    assert!(!f.frames[1].is_black());
    assert_eq!(
        f.frames[1].hash,
        u64::MAX,
        "every pixel brighter than its right neighbour"
    );
}

/// Episodes of 22 minutes that share a 60 s intro starting at each
/// `(intro_at, credits_at)` and 40 s of credits music followed by a quiet
/// tail; for tests outside this module too.
pub(crate) fn synthetic_season(seed: u64, at: &[(i64, i64)]) -> Vec<FileFeatures> {
    let mut rng = Rng(seed);
    let intro = rng.prints(ms_items(60_000));
    let credits = rng.prints(ms_items(40_000));
    let duration = 1_320_000;
    let [iw, ew] = windows(duration);
    let file = |rng: &mut Rng, intro_at: i64, credits_at: i64| {
        let mut ip = rng.prints(ms_items(intro_at));
        ip.extend(intro.iter().map(|v| rng.noisy(*v, 2)));
        ip.extend(rng.prints(ms_items(iw.len_ms) - ip.len()));
        let lead = ms_items(credits_at - ew.start_ms);
        let mut ep = rng.prints(lead);
        ep.extend(credits.iter().map(|v| rng.noisy(*v, 2)));
        let tail = ms_items(ew.len_ms) - ep.len();
        ep.extend(std::iter::repeat_n(0u32, tail).map(|_| rng.next() as u32));
        let quiet_from = credits_at + 40_000;
        FileFeatures {
            duration_ms: duration,
            intro: Features {
                prints: ip,
                ..silent_features(iw, &[])
            },
            end: Features {
                prints: ep,
                ..silent_features(ew, &[(quiet_from, duration)])
            },
            late: None,
            dialogue: None,
        }
    };
    at.iter().map(|&(i, c)| file(&mut rng, i, c)).collect()
}

/// Three episodes that share a 60 s intro (at different times) and 40 s of
/// credits music followed by a quiet tail.
#[test]
fn detect_finds_a_shared_intro_and_credits() {
    let files = synthetic_season(
        42,
        &[(30_000, 1_250_000), (95_000, 1_240_000), (5_000, 1_260_000)],
    );
    let refs: Vec<&FileFeatures> = files.iter().collect();
    let got = detect(&refs, &Params::default());
    for (f, (intro_at, credits_at)) in
        got.iter()
            .zip([(30_000, 1_250_000), (95_000, 1_240_000), (5_000, 1_260_000)])
    {
        let i = f.iter().find(|c| c.kind == Kind::Intro).expect("intro");
        assert!((i.start_ms - intro_at).abs() <= 1_000, "{i:?}");
        assert!(
            (i.end_ms.unwrap() - (intro_at + 60_000)).abs() <= 1_000,
            "{i:?}"
        );
        let c = f.iter().find(|c| c.kind == Kind::Credits).expect("credits");
        assert!((c.start_ms - credits_at).abs() <= 1_000, "{c:?}");
        assert_eq!(c.end_ms, None, "the quiet tail belongs to the credits");
        assert!(c.is_final);
        assert!(!f.iter().any(|c| c.kind == Kind::PostCredits));
    }
}

#[test]
fn decode_args_skip_non_keyframes_and_add_hardware() {
    let soft = extract::Decode::default();
    assert_eq!(soft.input_args(), ["-skip_frame", "nokey"]);
    let hw = extract::Decode {
        hwaccel: Some("vaapi".into()),
        device: Some("/dev/dri/renderD128".into()),
    };
    assert_eq!(
        hw.input_args(),
        [
            "-skip_frame",
            "nokey",
            "-hwaccel",
            "vaapi",
            "-hwaccel_device",
            "/dev/dri/renderD128"
        ]
    );
    let empty = extract::Decode {
        hwaccel: Some(String::new()),
        device: None,
    };
    assert_eq!(empty.input_args(), ["-skip_frame", "nokey"]);
}

/// A real ffmpeg pass over a generated file, when ffmpeg is installed.
#[tokio::test]
async fn extract_reads_both_windows_with_ffmpeg() {
    let ffmpeg = std::path::Path::new("ffmpeg");
    let ok = std::process::Command::new(ffmpeg)
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        eprintln!("ffmpeg not found; skipped");
        return;
    }
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("t.mkv");
    let made = std::process::Command::new(ffmpeg)
        .args(["-nostdin", "-loglevel", "error", "-f", "lavfi", "-i"])
        .arg("sine=frequency=440:duration=40")
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x90:rate=10:duration=40",
        ])
        .args(["-shortest", "-c:v", "mpeg4", "-c:a", "pcm_s16le"])
        .arg(&path)
        .status()
        .expect("ffmpeg");
    assert!(made.success());
    let ws = windows(40_000);
    let scorer = std::sync::Arc::new(score::testing::DarkScorer);
    let got = extract::extract(
        ffmpeg,
        &path,
        &ws,
        &extract::Decode::default(),
        Some(scorer),
        &tokio_util::sync::CancellationToken::new(),
    )
    .await
    .expect("extract");
    assert_eq!(got.len(), 2);
    // Only the end window is scored.
    assert_eq!(got[0].scorer, "");
    assert_eq!(got[1].scorer, "test-dark-v1");
    for (f, w) in got.iter().zip(ws) {
        assert_eq!(f.window, w);
        let secs = w.len_ms / 1000;
        // Keyframes only: the last keyframe gap (1.2 s here) may be missing.
        let n = f.frames.len() as i64;
        assert!(n <= secs * FPS && n >= secs * FPS - 3, "{n}");
        assert!(
            (f.loudness.len() as i64 - secs * 10).abs() <= 1,
            "{}",
            f.loudness.len()
        );
        assert!(!f.prints.is_empty());
    }
}

const LIT: Frame = Frame {
    hash: 0,
    luma: 100,
    peak: 220,
    dark: 40,
    score: 0,
};
const CARD: Frame = Frame {
    hash: 0,
    luma: 15,
    peak: 60,
    dark: 240,
    score: 0,
};

/// The frames of `window`: lit, except card frames over each span in `cards`.
fn card_frames(window: Window, cards: &[(i64, i64)]) -> Vec<Frame> {
    let n = (window.len_ms * FPS / 1000) as usize;
    (0..n)
        .map(|i| {
            let t = window.start_ms + i as i64 * 1000 / FPS;
            if cards.iter().any(|&(s, e)| (s..e).contains(&t)) {
                CARD
            } else {
                LIT
            }
        })
        .collect()
}

#[test]
fn card_runs_are_long_dark_text_spans() {
    let w = windows(1_320_000)[1];
    let mut f = silent_features(w, &[]);
    let at = w.start_ms;
    f.frames = card_frames(
        w,
        &[
            (at + 10_000, at + 40_000),   // 30 s: a run
            (at + 60_000, at + 65_000),   // 5 s: too short
            (at + 100_000, at + 112_000), // 12 s: a run
        ],
    );
    let p = cards::Params::default();
    let want = vec![(at + 10_000, at + 40_000), (at + 100_000, at + 112_000)];
    assert_eq!(cards::runs(&f, &p), want);
    // A short black fade between cards stays in the run.
    let i = (25_000 * FPS / 1000) as usize;
    let black = Frame {
        hash: 0,
        luma: 2,
        peak: 5,
        dark: 255,
        score: 0,
    };
    f.frames[i] = black;
    f.frames[i + 1] = black;
    assert_eq!(cards::runs(&f, &p), want);
    // A lit frame ends it; both halves are still long enough.
    f.frames[i] = LIT;
    assert_eq!(
        cards::runs(&f, &p),
        vec![
            (at + 10_000, at + 25_000),
            (at + 26_000, at + 40_000),
            (at + 100_000, at + 112_000)
        ]
    );
    // Black longer than the gap ends it too.
    for fr in &mut f.frames[i..i + 6] {
        *fr = black;
    }
    assert_eq!(
        cards::runs(&f, &p),
        vec![
            (at + 10_000, at + 25_000),
            (at + 28_000, at + 40_000),
            (at + 100_000, at + 112_000)
        ]
    );
    // A run up to the window end ends there.
    f.frames = card_frames(w, &[(at + 280_000, at + 300_000)]);
    assert_eq!(cards::runs(&f, &p), vec![(at + 280_000, at + 300_000)]);
}

#[test]
fn card_runs_need_mostly_dark_frames() {
    let w = windows(1_320_000)[1];
    let mut f = silent_features(w, &[]);
    let at = w.start_ms;
    f.frames = card_frames(w, &[(at + 10_000, at + 30_000)]);
    let p = cards::Params::default();
    // A dim scene passes the luma and peak test but is only 70% dark.
    let dim = |f: &mut Features, n: usize| {
        let first = (10_000 * FPS / 1000) as usize;
        for fr in &mut f.frames[first..first + n] {
            fr.dark = 180;
        }
    };
    // A few dim frames do not move the median.
    dim(&mut f, 15);
    assert_eq!(cards::runs(&f, &p), vec![(at + 10_000, at + 30_000)]);
    // Most of the run dim: rejected.
    dim(&mut f, 25);
    assert!(cards::runs(&f, &p).is_empty());
}

#[test]
fn card_within_needs_half_the_run_inside_the_span() {
    let runs = [(0, 10_000), (50_000, 80_000), (90_000, 100_000)];
    // An open span (credits to the file end) covers two runs: the one with
    // more overlap wins.
    assert_eq!(
        cards::within(&runs, (55_000, i64::MAX)),
        Some((50_000, 80_000))
    );
    // Covers 25 s of the 30 s run: that run.
    assert_eq!(
        cards::within(&runs, (55_000, 85_000)),
        Some((50_000, 80_000))
    );
    // Covers 10 s of it: less than half.
    assert_eq!(cards::within(&runs, (70_000, 85_000)), None);
    assert_eq!(cards::within(&runs, (20_000, 40_000)), None);
}

#[test]
fn card_season_length_needs_enough_agreeing_anchors() {
    let p = cards::Params::default();
    let run = |len: i64| Some((0, len));
    assert_eq!(
        cards::season_length(&[run(28_000), run(30_000), run(31_000)], &p),
        Some(30_000)
    );
    // Too few episodes with audio credits.
    assert_eq!(cards::season_length(&[run(30_000), run(30_000)], &p), None);
    // 3 of 5 agree: under 75 %.
    assert_eq!(
        cards::season_length(&[run(30_000), run(30_000), run(30_000), None, None], &p),
        None
    );
    // 3 of 4 agree.
    assert_eq!(
        cards::season_length(&[run(30_000), run(29_000), run(31_000), None], &p),
        Some(30_000)
    );
}

#[test]
fn card_pick_takes_the_last_run_of_the_season_length() {
    let p = cards::Params::default();
    let runs = [(0, 30_000), (100_000, 129_000), (200_000, 212_000)];
    // 12 s is under 0.6 x 30 s; the last fitting run wins.
    assert_eq!(cards::pick(&runs, 30_000, &p), Some((100_000, 129_000)));
    assert_eq!(cards::pick(&runs, 100_000, &p), None);
}

/// Four episodes with 30 s credits cards. Three share credits music; the
/// fourth has its own, so only the cards find its credits.
fn card_season(fourth_cards: bool) -> Vec<FileFeatures> {
    let at = [1_250_000, 1_240_000, 1_260_000, 1_230_000];
    let mut files = synthetic_season(7, &at.map(|c| (30_000, c)));
    let mut rng = Rng(99);
    for (f, &c) in files.iter_mut().zip(&at) {
        f.end.frames = card_frames(f.end.window, &[(c, c + 30_000)]);
    }
    let last = &mut files[3];
    last.end.prints = rng.prints(last.end.prints.len());
    // Its own music stops with the cards: quiet to the end.
    let w = last.end.window;
    last.end.loudness = silent_features(w, &[(at[3] + 30_000, last.duration_ms)]).loudness;
    if !fourth_cards {
        last.end.frames = card_frames(w, &[]);
    }
    files
}

#[test]
fn cards_fill_credits_where_audio_finds_none() {
    let files = card_season(true);
    let refs: Vec<&FileFeatures> = files.iter().collect();
    let got = detect(&refs, &Params::default());
    for f in &got[..3] {
        let c = f.iter().find(|c| c.kind == Kind::Credits).expect("credits");
        assert_eq!(c.source, Source::Fingerprint, "{c:?}");
    }
    let c = got[3]
        .iter()
        .find(|c| c.kind == Kind::Credits)
        .expect("card credits");
    assert_eq!(c.source, Source::Visual);
    assert_eq!(c.start_ms, 1_230_000);
    assert_eq!(
        c.end_ms, None,
        "quiet after the cards belongs to the credits"
    );
    assert!(c.is_final);
}

#[test]
fn cards_note_where_text_starts_before_audio_credits() {
    let mut files = card_season(true);
    // Episode 1: the text starts 5 s before the credits music.
    let w = files[0].end.window;
    files[0].end.frames = card_frames(w, &[(1_245_000, 1_275_000)]);
    let refs: Vec<&FileFeatures> = files.iter().collect();
    let got = detect(&refs, &Params::default());
    let credits = |i: usize| {
        got[i]
            .iter()
            .find(|c| c.kind == Kind::Credits)
            .expect("credits")
            .clone()
    };
    let text = |i: usize| {
        let c = credits(i);
        let d: serde_json::Value = serde_json::from_str(c.detail.as_deref()?).ok()?;
        d.get("text_ms")?.as_i64()
    };
    let c = credits(0);
    assert_eq!(c.source, Source::Fingerprint);
    assert!(
        c.start_ms > 1_245_000,
        "the start stays at the audio: {c:?}"
    );
    assert_eq!(text(0), Some(1_245_000), "{c:?}");
    // Cards that start with the music add nothing.
    assert_eq!(text(1), None);
    // A run that starts more than 30 s early is not text over the last scene.
    let p = cards::Params::default();
    let mut cands = vec![credits(1)];
    text_hint(&mut cands, Some((1_205_000, 1_275_000)), &p);
    assert_eq!(cands[0].detail, credits(1).detail);
    text_hint(&mut cands, Some((1_225_000, 1_275_000)), &p);
    assert!(cands[0]
        .detail
        .as_deref()
        .unwrap()
        .contains("\"text_ms\":1225000"));
}

/// [`card_season`] as a model sees it: the card frames fail the luma rule
/// but score high, every other frame scores low.
fn scored_season(fourth_cards: bool) -> Vec<FileFeatures> {
    let mut files = card_season(fourth_cards);
    for f in &mut files {
        f.end.scorer = "m1".to_string();
        for fr in &mut f.end.frames {
            fr.score = if *fr == CARD { 230 } else { 10 };
            fr.luma = 100;
        }
    }
    files
}

fn visual_credits(files: &[FileFeatures]) -> Option<Candidate> {
    let refs: Vec<&FileFeatures> = files.iter().collect();
    detect(&refs, &Params::default())[3]
        .iter()
        .find(|c| c.kind == Kind::Credits && c.source == Source::Visual)
        .cloned()
}

#[test]
fn scores_replace_the_card_rule_when_the_season_shares_a_scorer() {
    let files = scored_season(true);
    let c = visual_credits(&files).expect("scored card credits");
    assert_eq!(c.start_ms, 1_230_000);
    assert_eq!(c.confidence, 0.6);
    assert!(c.detail.as_deref().unwrap().contains("\"scorer\":\"m1\""));
    // Mixed scorers: the rule applies, and these frames fail it.
    let mut mixed = files;
    mixed[0].end.scorer = "m2".to_string();
    assert_eq!(visual_credits(&mixed), None);
}

#[test]
fn scores_give_sole_credits_near_the_end_when_cards_are_not_trusted() {
    let mut files = scored_season(true);
    // The audio-credited episodes score low everywhere: no season card look.
    for f in &mut files[..3] {
        for fr in &mut f.end.frames {
            fr.score = 10;
        }
    }
    let c = visual_credits(&files).expect("sole credits");
    assert_eq!(c.start_ms, 1_230_000);
    assert_eq!(c.confidence, 0.5);
    assert!(c.detail.as_deref().unwrap().contains("\"sole\":true"));
    // A run that ends long before the file end is not taken.
    let w = files[3].end.window;
    files[3].end.frames = card_frames(w, &[(1_150_000, 1_180_000)]);
    for fr in &mut files[3].end.frames {
        fr.score = if *fr == CARD { 230 } else { 10 };
    }
    assert_eq!(visual_credits(&files), None);
}

#[test]
fn cards_add_nothing_without_a_card_run() {
    let files = card_season(false);
    let refs: Vec<&FileFeatures> = files.iter().collect();
    let got = detect(&refs, &Params::default());
    assert!(
        !got[3].iter().any(|c| c.kind == Kind::Credits),
        "{:?}",
        got[3]
    );
}

#[test]
fn cards_are_not_trusted_when_audio_credits_are_not_cards() {
    let mut files = card_season(true);
    // Two of the three audio-matched episodes show their credits over a
    // lit scene: the season's credits are not cards.
    for f in &mut files[..2] {
        f.end.frames = card_frames(f.end.window, &[]);
    }
    let refs: Vec<&FileFeatures> = files.iter().collect();
    let got = detect(&refs, &Params::default());
    assert!(
        !got[3].iter().any(|c| c.kind == Kind::Credits),
        "{:?}",
        got[3]
    );
}

/// A 2-hour movie whose end window holds a scored card run from `cards`.
pub(crate) fn scored_movie(cards: (i64, i64), scorer: &str) -> FileFeatures {
    let dur = 7_200_000;
    let w = movie_window(dur);
    let mut frames = card_frames(w, &[cards]);
    for fr in &mut frames {
        fr.score = if *fr == CARD { 230 } else { 10 };
        fr.luma = 100;
    }
    let mut end = silent_features(w, &[(cards.1, dur)]);
    end.frames = frames;
    end.scorer = scorer.to_string();
    movie_features(dur, end)
}

#[test]
fn movies_get_credits_only_from_scores() {
    let p = Params::default();
    assert_eq!(movie_window(7_200_000).start_ms, 6_600_000);
    // Credits that end 30 s before the end, then quiet: they run to the end.
    let f = scored_movie((6_800_000, 7_170_000), "m1");
    let got = detect_movie(&f, &p);
    assert_eq!(got.len(), 1, "{got:?}");
    let c = &got[0];
    assert_eq!(
        (c.kind, c.source, c.start_ms),
        (Kind::Credits, Source::Visual, 6_800_000)
    );
    assert!(c.is_final && c.detail.as_deref().unwrap().contains("\"movie\":true"));
    // The movie's features survive the cache format with an empty intro.
    assert_eq!(FileFeatures::from_bytes(&f.to_bytes()), Some(f.clone()));
    // No scores: nothing. A run far from the end: nothing.
    assert!(detect_movie(&scored_movie((6_800_000, 7_170_000), ""), &p).is_empty());
    assert!(detect_movie(&scored_movie((6_700_000, 6_900_000), "m1"), &p).is_empty());
}

/// Four episodes like [`synthetic_season`], but the fourth's intro is at
/// 400 s, past its 330 s intro window; also returns that episode's late
/// window, which holds it.
pub(crate) fn late_season(seed: u64) -> (Vec<FileFeatures>, Features) {
    let mut files = synthetic_season(
        seed,
        &[
            (30_000, 1_250_000),
            (60_000, 1_240_000),
            (5_000, 1_260_000),
            (20_000, 1_230_000),
        ],
    );
    let mut rng = Rng(seed + 1);
    let a = ms_items(30_000);
    let theme: Vec<u32> = files[0].intro.prints[a..a + ms_items(60_000)].to_vec();
    let late = late_window(1_320_000).expect("late window");
    let mut lp = rng.prints(ms_items(400_000 - late.start_ms));
    lp.extend(theme.iter().map(|v| rng.noisy(*v, 2)));
    lp.extend(rng.prints(ms_items(late.len_ms) - lp.len()));
    let n = files[3].intro.prints.len();
    files[3].intro.prints = rng.prints(n);
    let late = Features {
        prints: lp,
        ..silent_features(late, &[])
    };
    (files, late)
}

#[test]
fn a_late_window_finds_the_intro_after_a_long_cold_open() {
    assert_eq!(
        late_window(1_320_000).map(|w| (w.start_ms, w.len_ms)),
        Some((330_000, 330_000))
    );
    let (mut files, late) = late_season(11);
    let refs: Vec<&FileFeatures> = files.iter().collect();
    let got = detect(&refs, &Params::default());
    assert!(!got[3].iter().any(|c| c.kind == Kind::Intro));
    assert_eq!(wants_late(&got), [3]);

    files[3].late = Some(late);
    let refs: Vec<&FileFeatures> = files.iter().collect();
    let got = detect(&refs, &Params::default());
    let i = got[3]
        .iter()
        .find(|c| c.kind == Kind::Intro)
        .expect("late intro");
    assert!((i.start_ms - 400_000).abs() <= 1_000, "{i:?}");
    assert!(i.detail.as_deref().unwrap().contains("\"late\":true"));
    assert!(wants_late(&got).is_empty());
    // A season where most episodes have no intro asks for no late reads.
    let sparse = vec![got[0].clone(), vec![], vec![]];
    assert!(wants_late(&sparse).is_empty());
    // A short file has no room for a late window.
    assert_eq!(late_window(200_000), None);
}

#[test]
fn subtitles_keep_dialogue_cues_only() {
    let srt = "1\n00:00:01,000 --> 00:00:02,500\n<i>Where were you?</i>\n\n\
               2\n00:00:03,000 --> 00:00:04,000\n♪ la la la ♪\n\n\
               3\n00:00:05,000 --> 00:00:06,000\n[door slams]\n\n\
               4\n00:00:07,000 --> 00:00:08,000\n{\\an8}(sighs)\nFine.\n\n\
               5\nbroken\n";
    assert_eq!(
        subs::parse_srt(srt, 60_000),
        [(61_000, 62_500), (67_000, 68_000)]
    );
    assert_eq!(
        subs::dialogue_in(&[(0, 5_000), (8_000, 9_000)], 4_000, 8_500),
        1_500
    );
    let cues = vec![(1, 2), (i64::MAX - 1, i64::MAX)];
    assert_eq!(subs::from_bytes(&subs::to_bytes(&cues)), Some(cues));
    assert_eq!(subs::from_bytes(b"MSS1\x02\0\0\0"), None);

    let info = |tracks: &str| format!(r#"{{"tracks":[{{"type":"video"}},{tracks}]}}"#);
    let forced = r#"{"type":"subtitle","subtitle_format":"srt","forced":true,"default":true}"#;
    let pgs = r#"{"type":"subtitle","subtitle_format":"pgs"}"#;
    let ass = r#"{"type":"subtitle","subtitle_format":"ass"}"#;
    let srt_default = r#"{"type":"subtitle","subtitle_format":"srt","default":true}"#;
    assert_eq!(
        subs::pick_track(&info(&format!("{forced},{pgs},{ass}"))),
        Some(2)
    );
    assert_eq!(
        subs::pick_track(&info(&format!("{ass},{srt_default}"))),
        Some(1)
    );
    assert_eq!(subs::pick_track(&info(&format!("{forced},{pgs}"))), None);
    assert_eq!(subs::pick_track("{}"), None);
}

#[test]
fn dialogue_inside_picture_credits_rejects_them() {
    let p = Params::default();
    let mut f = scored_movie((6_800_000, 7_170_000), "m1");
    f.dialogue = Some(vec![(6_000_000, 6_790_000)]);
    let ok = detect_movie(&f, &p);
    assert_eq!(ok.len(), 1, "dialogue before the credits is fine");
    assert!(ok[0].detail.as_deref().unwrap().contains("\"subs\":true"));
    f.dialogue = Some(vec![(6_900_000, 6_905_000)]);
    assert!(detect_movie(&f, &p).is_empty(), "5 s of talk: a dark scene");

    // The same for a season episode that gets credits from cards.
    let mut files = scored_season(true);
    files[3].dialogue = Some(vec![(1_240_000, 1_250_000)]);
    assert_eq!(visual_credits(&files), None);
    files[3].dialogue = Some(vec![]);
    assert!(visual_credits(&files).is_some());
}

/// Subtitle cues come out of the same ffmpeg pass, in file times.
#[tokio::test]
async fn extract_reads_subtitle_cues_in_the_windows() {
    let ffmpeg = std::path::Path::new("ffmpeg");
    let ok = std::process::Command::new(ffmpeg)
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        eprintln!("ffmpeg not found; skipped");
        return;
    }
    let dir = tempfile::tempdir().expect("dir");
    let srt = dir.path().join("t.srt");
    std::fs::write(
        &srt,
        "1\n00:00:02,000 --> 00:00:04,000\nHello there.\n\n\
         2\n00:00:33,000 --> 00:00:35,000\nGoodbye.\n\n\
         3\n00:00:36,000 --> 00:00:37,000\n♪ theme ♪\n",
    )
    .unwrap();
    let path = dir.path().join("t.mkv");
    let made = std::process::Command::new(ffmpeg)
        .args(["-nostdin", "-loglevel", "error", "-f", "lavfi", "-i"])
        .arg("sine=frequency=440:duration=40")
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x90:rate=10:duration=40",
            "-i",
        ])
        .arg(&srt)
        .args(["-map", "0", "-map", "1", "-map", "2"])
        .args([
            "-shortest",
            "-c:v",
            "mpeg4",
            "-c:a",
            "pcm_s16le",
            "-c:s",
            "srt",
        ])
        .arg(&path)
        .status()
        .expect("ffmpeg");
    assert!(made.success());
    let ws = windows(40_000);
    let (got, cues) = extract::extract_with_subs(
        ffmpeg,
        &path,
        &ws,
        &extract::Decode::default(),
        None,
        Some(0),
        &tokio_util::sync::CancellationToken::new(),
    )
    .await
    .expect("extract");
    assert_eq!(got.len(), 2);
    let cues = cues.expect("cues");
    assert_eq!(cues.len(), 2, "{cues:?}");
    assert!((cues[0].0 - 2_000).abs() <= 100, "{cues:?}");
    assert!((cues[1].0 - 33_000).abs() <= 100, "{cues:?}");
    // A subtitle track that is not there: the pass is read again without
    // subtitles (no cues, still features).
    let (got, cues) = extract::extract_with_subs(
        ffmpeg,
        &path,
        &ws,
        &extract::Decode::default(),
        None,
        Some(3),
        &tokio_util::sync::CancellationToken::new(),
    )
    .await
    .expect("extract");
    assert_eq!(got.len(), 2);
    assert_eq!(cues, None);
}
