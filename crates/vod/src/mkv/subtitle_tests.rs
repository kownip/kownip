use super::*;
use crate::media::{self, CodecId as C, MediaType as M};
use std::process::Command;
const SRT:&str="1\n00:00:00,500 --> 00:00:02,000\nHello <i>world</i> & friends\n\n2\n00:00:02,500 --> 00:00:04,000\nSecond cue\n";
const ASS: &str = r"[Script Info]
ScriptType: v4.00+
PlayResX: 640
PlayResY: 360

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,Arial,16,&Hffffff,&Hffffff,&H0,&H0,0,0,0,0,100,100,0,0,1,1,0,2,10,10,10,0

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.50,0:00:02.00,Default,,0,0,0,,{\i1}Italic{\i0}\Nnext line
Dialogue: 0,0:00:02.50,0:00:04.00,Default,,0,0,0,,{\an8}Top
";
const VTT:&str="WEBVTT\n\n00:00:00.600 --> 00:00:02.100\nWebVTT cue one\n\n00:00:02.600 --> 00:00:04.000\nWebVTT cue two\n";
// TestSubtitleTracksFromFFmpeg. As in Go, skip when ffmpeg cannot generate the fixture.
#[test]
fn subtitles_from_ffmpeg() {
    // Spawns a child process (Go oracle, helper or ffmpeg): one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    // A real encoder: one at a time across the whole suite, so the machine is
    // never running several ffmpeg encodes beside everything else.
    let _encoder = crate::test_support::serial_slot("real-encoder");
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in [
        ("en.srt", SRT),
        ("jp.srt", SRT),
        ("a.ass", ASS),
        ("w.vtt", VTT),
    ] {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    let out = dir.path().join("subs.mkv");
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-v",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        "testsrc=size=320x180:rate=25:duration=4",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:duration=4",
    ]);
    for name in ["en.srt", "jp.srt", "a.ass", "w.vtt"] {
        cmd.arg("-i").arg(dir.path().join(name));
    }
    cmd.args([
        "-map",
        "0:v",
        "-map",
        "1:a",
        "-map",
        "2:s",
        "-map",
        "3:s",
        "-map",
        "4:s",
        "-map",
        "5:s",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-c:a",
        "aac",
        "-c:s:0",
        "srt",
        "-c:s:1",
        "srt",
        "-c:s:2",
        "ass",
        "-c:s:3",
        "webvtt",
        "-metadata:s:s:0",
        "language=eng",
        "-metadata:s:s:1",
        "language=jpn",
        "-disposition:s:1",
        "forced",
        "-metadata:s:s:2",
        "language=eng",
        "-metadata:s:s:2",
        "title=Styled",
        "-metadata:s:s:3",
        "language=eng",
        "-metadata:s:s:3",
        "title=Web",
        "-disposition:s:0",
        "default",
    ])
    .arg(&out);
    if !cmd.output().is_ok_and(|o| o.status.success()) {
        return;
    }
    let data = std::fs::read(out).unwrap();
    let p = media::ParseParams {
        codecs_mask: u64::MAX,
        max_frame_count: 1 << 20,
        max_frames_size: 1 << 60,
        ..Default::default()
    };
    let tracks = parse_all(&data, &p).unwrap();
    let subs: Vec<_> = tracks
        .iter()
        .filter(|t| t.media_info.media_type == M::Subtitle)
        .collect();
    assert_eq!(subs.len(), 4);
    let expected = [
        (
            C::SRT,
            "eng",
            "",
            false,
            true,
            [500, 2500],
            [1500, 1500],
            "Hello",
        ),
        (
            C::SRT,
            "jpn",
            "",
            true,
            false,
            [500, 2500],
            [1500, 1500],
            "Hello",
        ),
        (
            C::ASS,
            "eng",
            "Styled",
            false,
            false,
            [500, 2500],
            [1500, 1500],
            "Italic",
        ),
        (
            C::WebVTT,
            "eng",
            "Web",
            false,
            false,
            [600, 2600],
            [1500, 1400],
            "WebVTT cue",
        ),
    ];
    for (i, (tr, w)) in subs.iter().zip(expected).enumerate() {
        let info = &tr.media_info;
        assert_eq!(info.codec_id, w.0);
        assert_eq!(info.tags.lang_str, w.1);
        assert_eq!(info.tags.title, w.2);
        assert_eq!(tr.forced, w.3);
        assert_eq!(info.tags.is_default, w.4);
        assert_eq!(tr.index, i as u32);
        assert!(tr.frames.is_empty() && tr.frame_count == 0);
        assert_eq!(tr.subtitle_blocks.len(), 2);
        assert!(!tr.subtitle_truncated);
        for (j, b) in tr.subtitle_blocks.iter().enumerate() {
            assert_eq!((b.start_ms, b.duration_ms), (w.5[j], w.6[j]));
            assert!(b.offset + b.size as u64 <= data.len() as u64);
            if j == 0 {
                assert!(data[b.offset as usize..(b.offset + b.size as u64) as usize]
                    .windows(w.7.len())
                    .any(|s| s == w.7.as_bytes()));
            }
        }
    }
    let mut without = p;
    without.codecs_mask &= !(media::codec_flag(C::SRT)
        | media::codec_flag(C::ASS)
        | media::codec_flag(C::SSA)
        | media::codec_flag(C::WebVTT));
    let other = parse_all(&data, &without).unwrap();
    assert!(other.iter().all(|t| t.media_info.media_type != M::Subtitle));
    let av: Vec<_> = tracks
        .into_iter()
        .filter(|t| t.media_info.media_type != M::Subtitle)
        .collect();
    assert_eq!(av, other);
}
