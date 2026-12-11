use super::extract::{self};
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
