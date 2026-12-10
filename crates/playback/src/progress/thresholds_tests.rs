//! The resume-threshold tests, ported from
//! `internal/playback/progress/thresholds_test.go`.

use super::*;

#[test]
fn thresholds_defaults_match_built_in() {
    // Nil thresholds keep the behaviour from before they existed: any saved
    // position resumes, and 90% marks the item watched.
    let thresholds = or_default(None);
    assert!(
        thresholds.resumable(1, 1000),
        "1 ms should resume by default"
    );
    assert!(!thresholds.watched(899, 1000));
    assert!(thresholds.watched(900, 1000));
}

#[test]
fn thresholds_resume_and_watched() {
    let thresholds = Thresholds::new(10, 95);
    // (name, position, duration, resume, watched)
    let cases = [
        ("below minimum", 99, 1000, false, false),
        ("at minimum", 100, 1000, true, false),
        ("below watched", 949, 1000, true, false),
        ("at watched", 950, 1000, true, true),
    ];
    for (name, position, duration, resume, watched) in cases {
        assert_eq!(
            thresholds.resumable(position, duration),
            resume,
            "{name}: resumable"
        );
        assert_eq!(
            thresholds.watched(position, duration),
            watched,
            "{name}: watched"
        );
    }
}

#[test]
fn thresholds_set_applies() {
    let thresholds = Thresholds::new(0, 90);
    thresholds.set_min(50);
    thresholds.set_max(100);
    assert!(!thresholds.resumable(400, 1000));
    assert!(thresholds.resumable(500, 1000));
    assert!(!thresholds.watched(999, 1000));
    assert!(thresholds.watched(1000, 1000));
}
