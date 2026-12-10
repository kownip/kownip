//! Unit tests of the parts. The corpus tests (`tests/release_corpus.rs`)
//! cover whole names.

use super::episode::{bare, exx, nxn, sxxexx};
use super::quality::{quality, Evidence};
use super::token::{sep, tokenize};
use super::*;

#[test]
fn tokenize_keeps_separators_and_depth() {
    let t = tokenize("A.B-C [D] (E_F)");
    let texts: Vec<&str> = t.iter().map(|t| t.text).collect();
    assert_eq!(texts, ["A", "B", "C", "D", "E", "F"]);
    assert_eq!(t[1].sep, sep::DOT);
    assert_eq!(t[2].sep, sep::DASH);
    assert_eq!(t[3].depth, 1);
    assert_eq!(t[3].sep, sep::SPACE | sep::OPEN);
    assert_eq!(t[5].sep, sep::UNDERSCORE);
    assert!(tokenize("").is_empty());
    assert!(tokenize("...---").is_empty());
}

#[test]
fn tokenize_keeps_plus_and_apostrophe_inside() {
    let t = tokenize("DD+5.1.Director's.Cut");
    let texts: Vec<&str> = t.iter().map(|t| t.text).collect();
    assert_eq!(texts, ["DD+5", "1", "Director's", "Cut"]);
}

#[test]
fn episode_tokens() {
    let se = sxxexx("S01E05E06").unwrap();
    assert_eq!((se.season, se.episodes), (Some(1), vec![5, 6]));
    assert_eq!(sxxexx("s2024e05").unwrap().season, Some(2024));
    assert_eq!(sxxexx("S01").unwrap().episodes, Vec::<u32>::new());
    assert_eq!(sxxexx("S01E05v2").unwrap().version, Some(2));
    assert!(sxxexx("Show").is_none());
    assert!(sxxexx("S01E").is_none());
    assert_eq!(nxn("1x05").unwrap().episodes, vec![5]);
    assert!(nxn("1920x1080").is_none());
    assert!(nxn("x264").is_none());
    assert_eq!(exx("EP05").unwrap().episodes, vec![5]);
    assert_eq!(bare("05v2"), Some((5, Some(2))));
    assert_eq!(bare("12345"), None);
}

#[test]
fn quality_rules() {
    let q = |source, resolution, modifier| {
        quality(&Evidence {
            source,
            resolution,
            modifier,
            ..Evidence::default()
        })
    };
    assert_eq!(
        q(Source::Bluray, Some(2160), Modifier::Remux),
        Quality::Remux2160p
    );
    assert_eq!(
        q(Source::Bluray, Some(720), Modifier::Remux),
        Quality::Bluray720p
    );
    assert_eq!(
        q(Source::Unknown, None, Modifier::Remux),
        Quality::Remux1080p
    );
    assert_eq!(q(Source::WebDl, None, Modifier::None), Quality::WebDl480p);
    assert_eq!(q(Source::Hdtv, None, Modifier::None), Quality::Sdtv);
    assert_eq!(
        q(Source::Unknown, Some(1080), Modifier::None),
        Quality::Hdtv1080p
    );
    assert_eq!(q(Source::Unknown, None, Modifier::None), Quality::Unknown);
    assert_eq!(
        q(Source::Bluray, Some(1080), Modifier::BrDisk),
        Quality::BrDisk
    );
}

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

#[test]
fn never_panics_on_odd_text() {
    for s in [
        "\u{0}",
        "[[[[",
        "]]]]",
        "-",
        "S",
        "S9999999999E1",
        "tt",
        "tmdb",
        "1x",
        "【",
        "Ep",
        "Season",
        "a\u{301}",
    ] {
        let _ = parse(s);
    }
}

#[test]
fn a_quality_key_has_a_display_name() {
    assert_eq!(Quality::name_of_key("webdl-1080p"), Some("WEBDL-1080p"));
    assert_eq!(Quality::name_of_key("remux-2160p"), Some("Remux-2160p"));
    assert_eq!(Quality::name_of_key("webdl1080p"), None);
    for q in Quality::all() {
        assert_eq!(Quality::name_of_key(q.key()), Some(q.name()));
    }
}
