//! Unit tests of the parts. The corpus tests (`tests/release_corpus.rs`)
//! cover whole names.

use super::*;

#[test]
fn whole_name() {
    let p = parse("The.Show.S01E05.2160p.AMZN.WEB-DL.DDP5.1.HDR.H.265-GRP");
    assert_eq!(p.title, "The Show");
    assert_eq!(p.episodes.seasons, [1]);
    assert_eq!(p.episodes.episodes, [5]);
    assert_eq!(p.quality, Quality::WebDl2160p);
    assert_eq!(p.service, Some("AMZN"));
    assert_eq!(p.group.as_deref(), Some("GRP"));
    assert!(p.junk.is_none());
}

#[test]
fn a_dash_number_after_the_title_is_absolute() {
    for name in [
        "[Kaizoku].Jujutsu.Kaisen-03.BD.1080p.[F87A51A2].mkv",
        "[Kaizoku].Jujutsu.Kaisen-03.BD.1080p.[F87A51A2]",
    ] {
        let e = parse(name).episodes;
        assert_eq!(e.absolute, vec![3], "{name}");
        assert!(e.episodes.is_empty(), "{name}");
        assert!(e.seasons.is_empty(), "{name}");
    }
}
