use super::*;
use std::collections::HashMap;

#[test]
fn check_table() {
    struct Tc(
        &'static str,
        &'static str,
        &'static [&'static str],
        bool,
        bool,
    );
    let cases = [
        Tc(
            "hls",
            "fmp4",
            &["h264", "aac", "flac", "webvtt"],
            true,
            true,
        ),
        Tc("hls", "fmp4", &["vp9"], true, false),
        Tc("hls", "mpegts", &["h264", "aac"], true, true),
        Tc("hls", "mpegts", &["hevc"], true, false),
        Tc("hls", "mpegts", &["h264", "flac"], true, false),
        Tc("dash", "fmp4", &["hevc", "eac3"], true, true),
        // Task A1: the DASH MP4 mask now matches codecInfoFor (G2/G3).
        Tc("dash", "fmp4", &["mp3"], true, true),
        Tc("dash", "fmp4", &["dts"], true, true),
        Tc("dash", "fmp4", &["flac"], true, true),
        Tc("dash", "fmp4", &["vp9"], true, false),
        Tc("dash", "webm", &["vp9", "opus", "av1"], true, true),
        Tc("dash", "webm", &["h264"], true, false),
        Tc("hls", "webm", &["vp9"], false, false),
        Tc("dash", "mpegts", &["h264"], false, false),
        Tc("", "", &["h264"], false, false),
    ];
    for tc in cases {
        let (supported, served) = check(tc.0, tc.1, tc.2);
        assert!(
            supported == tc.3 && served == tc.4,
            "Check({:?},{:?},{:?}) = ({supported},{served}), want ({},{})",
            tc.0,
            tc.1,
            tc.2,
            tc.3,
            tc.4
        );
    }
}

#[test]
fn valid_pairs() {
    for target in targets() {
        assert!(
            valid(target.protocol.0, target.packager.0),
            "Valid({target:?}) = false"
        );
    }
    for (a, b) in [("hls", "webm"), ("dash", "mpegts"), ("auto", "fmp4")] {
        assert!(!valid(a, b), "Valid({a:?},{b:?}) = true, want false");
    }
}

#[test]
fn serves_table() {
    assert!(serves("hls", "fmp4", "h264"), "hls+fmp4 should serve h264");
    assert!(
        !serves("hls", "mpegts", "hevc"),
        "hls+mpegts must not promise HEVC"
    );
    assert!(
        !serves("dash", "webm", "flac"),
        "dash+webm must not promise FLAC"
    );
}

#[test]
fn entries_sorted_and_complete() {
    let entries = entries();
    assert!(!entries.is_empty(), "no entries");
    let mut seen: HashMap<Target, Vec<&str>> = HashMap::new();
    for (i, e) in entries.iter().enumerate() {
        seen.entry(e.target).or_default().push(e.codec);
        if i > 0 {
            let p = &entries[i - 1];
            assert!(
                !(p.target.protocol > e.target.protocol
                    || (p.target.protocol == e.target.protocol
                        && p.target.packager > e.target.packager)
                    || (p.target == e.target && p.codec >= e.codec)),
                "entries not sorted at {i}: {p:?} then {e:?}"
            );
        }
    }
    for target in targets() {
        let codecs = seen.get(&target).cloned().unwrap_or_default();
        assert!(!codecs.is_empty(), "target {target:?} has no entries");
        for codec in codecs {
            assert!(
                serves(target.protocol.0, target.packager.0, codec),
                "entry {target:?}/{codec} not served by the table"
            );
        }
    }
}

#[test]
fn image_based_subtitle_names() {
    for name in [
        "pgs",
        "hdmv_pgs_subtitle",
        "dvdsub",
        "vobsub",
        "dvb_subtitle",
    ] {
        assert!(
            image_based_subtitle(name),
            "ImageBasedSubtitle({name:?}) = false"
        );
    }
    for name in ["webvtt", "srt", "subrip", "ass", "mov_text", ""] {
        assert!(
            !image_based_subtitle(name),
            "ImageBasedSubtitle({name:?}) = true"
        );
    }
}
