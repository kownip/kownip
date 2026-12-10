//! Token grammar, truncation, number formats and token parsing.

use super::pattern::*;
use super::*;

#[test]
fn simplify_matches_comparer() {
    for name in [
        "Series Title",
        "series_title",
        "Series.Title",
        "SERIES-TITLE",
        "SeriesTitle",
    ] {
        assert_eq!(simplify(name), "seriestitle");
    }
}

#[test]
fn truncate_rules() {
    let t = "The Fantastic Life of Mr. Sisko";
    let cases = [
        (None, t.to_string()),
        (Some("0"), t.to_string()),
        (Some("abc"), t.to_string()),
        (Some("100"), t.to_string()),
        (Some("31"), t.to_string()),
        (Some("16"), "The Fantastic{ellipsis}".to_string()),
        (Some("17"), "The Fantastic{ellipsis}".to_string()),
        (Some("18"), "The Fantastic L{ellipsis}".to_string()),
        (Some("-13"), "{ellipsis}Mr. Sisko".to_string()),
        (Some("-31"), t.to_string()),
        (Some("2"), "{ellipsis}".to_string()),
        (Some(" 16 "), "The Fantastic{ellipsis}".to_string()),
    ];
    for (m, want) in cases {
        assert_eq!(truncate(t, m), want, "{m:?}");
    }
    assert_eq!(truncate("  ", Some("5")), "");
    assert_eq!(truncate("éééééé", Some("5")), "é{ellipsis}");
}

#[test]
fn number_formats() {
    let cases: [(u32, Option<&str>, &str); 16] = [
        (6, None, "6"),
        (6, Some("0"), "6"),
        (6, Some("00"), "06"),
        (15, Some("0000"), "0015"),
        (123, Some("00"), "123"),
        (0, Some("#"), ""),
        (0, Some("0"), "0"),
        (5, Some("D3"), "005"),
        (5, Some("d"), "5"),
        (255, Some("X"), "FF"),
        (255, Some("x4"), "00ff"),
        (5, Some("G"), "5"),
        (5, Some("F1"), "5.0"),
        (1234, Some("N0"), "1,234"),
        (6, Some("#0"), "6"),
        (6, Some("0#"), "06"),
    ];
    for (v, f, want) in cases {
        assert_eq!(format_number(v, f), want, "{v} {f:?}");
    }
    assert_eq!(replace_number_token("{episode:00}", 6), "06");
    assert_eq!(replace_number_token("{season}", 6), "6");
}

#[test]
fn season_episode_scan() {
    let p = "{Series Title} - S{season:00}E{episode:00} - {Episode Title}";
    let m = find_with_separators(&SEASON_EPISODE_CORE, p);
    assert_eq!(m.len(), 1);
    assert_eq!(&m[0].core[0], "S{season:00}E{episode:00}");
    assert_eq!(&m[0].core["es"], "E");
    assert_eq!(m[0].separator, " - ");
    let m = find_with_separators(
        &SEASON_EPISODE_CORE,
        "{Series Title} - {season}x{episode:00}",
    );
    assert_eq!(m[0].separator, " - ");
    assert_eq!(&m[0].core["es"], "x");
    let m = find_with_separators(&SEASON_EPISODE_CORE, "[S{season}E{episode}]");
    assert_eq!(m[0].separator, "");
    let m = find_with_separators(
        &SEASON_EPISODE_CORE,
        "S{season:00}.E{episode:00}.{Episode.Title}",
    );
    assert_eq!(&m[0].core["es"], ".E");
    assert_eq!(m[0].separator, ".");
    let m = find_with_separators(
        &SEASON_EPISODE_CORE,
        "{season}x{episode}.{season}x{episode}",
    );
    assert_eq!(m.len(), 2);
    let m = find_with_separators(
        &ABSOLUTE_CORE,
        "{Series Title} - {absolute:000} - {Episode Title}",
    );
    assert_eq!(m[0].separator, " - ");
    let m = find_with_separators(&ABSOLUTE_CORE, "[{absolute:000}]");
    assert_eq!(m[0].separator, "");
}

#[test]
fn token_grammar() {
    let cfg = Config::default();
    let echo = |t: &Tok| {
        Some(match t.key.as_str() {
            "a" => "one two".to_string(),
            "ab" => format!("[{}]", t.custom.unwrap_or("-")),
            "empty" => String::new(),
            "keep" => return None,
            "group" => t.default_value("dflt"),
            _ => String::new(),
        })
    };
    let cases = [
        ("{A}", Flavour::Sonarr, "ONE TWO"),
        ("{a}", Flavour::Sonarr, "one two"),
        ("{a.b}", Flavour::Sonarr, "[-]"),
        ("{A:x y}", Flavour::Sonarr, "ONE TWO"),
        ("{A B:x y}", Flavour::Sonarr, "[X Y]"),
        ("{A B:x-}", Flavour::Sonarr, "[X]-"),
        ("{A B:x|y}", Flavour::Sonarr, "{A B:x|y}"),
        ("{A B:x|y}", Flavour::Radarr, "[XY]"),
        ("{(Empty)}", Flavour::Sonarr, ""),
        ("[{Empty}]", Flavour::Sonarr, "[]"),
        ("{Keep}", Flavour::Sonarr, "{Keep}"),
        ("{{A}}", Flavour::Sonarr, "{A}"),
        ("{{A}}", Flavour::Radarr, "{ONE TWO}"),
        ("{Group}", Flavour::Sonarr, "dflt"),
        ("{-Group}", Flavour::Sonarr, ""),
        ("{Group]}", Flavour::Sonarr, ""),
        ("{imdb-{Group}}", Flavour::Radarr, ""),
        ("{edition-{A}}", Flavour::Radarr, "{edition-ONE TWO}"),
        ("{ Unknown }", Flavour::Sonarr, ""),
        ("{bad token here}", Flavour::Sonarr, "{bad token here}"),
    ];
    for (p, flavour, want) in cases {
        assert_eq!(
            replace_tokens(p, flavour, &cfg, false, &echo),
            want,
            "{p} {flavour:?}"
        );
    }
    // The escape pass keeps escapes and doubles braces in values.
    let braces = |_: &Tok| Some("x{y}".to_string());
    assert_eq!(
        replace_tokens("{{A}} {B}", Flavour::Sonarr, &cfg, true, &braces),
        "{{A}} X{{Y}}"
    );
}

#[test]
fn segments() {
    assert_eq!(split_segments("a\\b//c/"), vec!["a", "b", "c"]);
    assert_eq!(finish_segment("a  b..c-{ellipsis}"), "a b.c-...");
    assert_eq!(finish_segment("CON.x - "), "CON_x");
}

#[test]
fn parse_tokens_reports() {
    let refs = parse_tokens(
        "{Series Title} - S{season:00}E{episode:00} {[Quality Full]} {Foo Bar:5} {{x}}",
    )
    .unwrap();
    let names: Vec<&str> = refs.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Series Title",
            "season",
            "episode",
            "Quality Full",
            "Foo Bar"
        ]
    );
    assert_eq!(refs[0].canonical, Some("Series Title"));
    assert_eq!(refs[1].modifier.as_deref(), Some("00"));
    assert_eq!(refs[3].prefix, "[");
    assert_eq!(refs[3].suffix, "]");
    assert_eq!(refs[4].canonical, None);
    assert_eq!(refs[4].offset, 60);
    assert_eq!(
        parse_tokens("{Series Title"),
        Err(FormatError::StrayBrace(0))
    );
    assert_eq!(parse_tokens("a } b"), Err(FormatError::StrayBrace(2)));
    let movie = parse_tokens_in(
        "{Movie Title} {{tmdb-{TmdbId}}} {imdb-{ImdbId}}",
        FormatKind::MovieFile,
    )
    .unwrap();
    let names: Vec<_> = movie.iter().map(|r| r.canonical).collect();
    assert_eq!(names, [Some("Movie Title"), Some("TmdbId"), Some("ImdbId")]);
    let folder =
        parse_tokens_in("{Series Title} {Quality Full}", FormatKind::SeriesFolder).unwrap();
    assert_eq!(folder[1].canonical, None);
    let season = parse_tokens_in(
        "Season {season:00} {Season Title}",
        FormatKind::SeasonFolder,
    )
    .unwrap();
    assert!(season.iter().all(|r| r.canonical.is_some()));
}

#[test]
fn known_token_lists() {
    assert!(known_tokens(FormatKind::MovieFile).contains(&"Edition Tags"));
    assert!(known_tokens(FormatKind::MovieFile).contains(&"MediaInfo 3D"));
    assert!(!known_tokens(FormatKind::MovieFolder).contains(&"Quality Full"));
    assert!(known_tokens(FormatKind::EpisodeFile).contains(&"Episode Title"));
    assert!(!known_tokens(FormatKind::EpisodeFile).contains(&"MediaInfo 3D"));
    assert!(known_tokens(FormatKind::SeasonFolder).contains(&"Season Title"));
    assert!(!known_tokens(FormatKind::SeriesFolder).contains(&"Season"));
}

#[test]
fn style_codes() {
    for code in 0..=5u8 {
        let s = MultiEpisodeStyle::try_from(code).unwrap();
        assert_eq!(s.code(), code);
    }
    assert_eq!(MultiEpisodeStyle::try_from(6), Err(6));
    assert_eq!(
        MultiEpisodeStyle::from_code_lossy(9),
        MultiEpisodeStyle::Extend
    );
    assert_eq!(
        MultiEpisodeStyle::default(),
        MultiEpisodeStyle::PrefixedRange
    );
    assert_eq!(
        Limits::default(),
        Limits {
            max_path: 4096,
            max_name: 255
        }
    );
    assert_eq!(Limits::windows().max_path, 259);
}
