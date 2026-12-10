//! Sonarr episode-file cases, continued: OriginalTitleFixture fallback rules,
//! CustomFormatsFixture, MultiEpisodeFixture, EpisodeTitleCollapseFixture and
//! MultiEpisodeTitleFixture.

use super::episode_tests::{build, ep, file, south_park, std_cfg, sushi};
use super::*;

/// OriginalTitleFixture: the file has `Id = 5` unless the case says new.
#[test]
fn original_title_fallback_rules() {
    let my = |kind| SeriesInfo {
        title: "My Series".into(),
        kind,
        ..SeriesInfo::default()
    };
    let mut daily_ep = ep(15, 6, Some(123), "City Sushi");
    daily_ep.air_date = Some("2022-04-28".into());
    type Case<'a> = (SeriesKind, &'a str, &'a str, Option<&'a str>, bool, &'a str);
    let cases: [Case; 10] = [
        (
            SeriesKind::Standard,
            "{Series Title} - S{season:00}E{episode:00} - {Episode Title} {[Original Title]}",
            "My Series - S15E06 - City Sushi",
            Some("my.series.s15e06"),
            false,
            "My Series - S15E06 - City Sushi [my.series.s15e06]",
        ),
        (
            SeriesKind::Standard,
            "{Original Title} {Quality Title}",
            "My Series - S15E06 - City Sushi",
            None,
            false,
            "My Series - S15E06 - City Sushi HDTV-720p",
        ),
        (
            SeriesKind::Daily,
            "{Original Title} {Quality Title}",
            "My Series - 2022-04-28 - City Sushi",
            None,
            false,
            "My Series - 2022-04-28 - City Sushi HDTV-720p",
        ),
        (
            SeriesKind::Anime,
            "{Original Title} {Quality Title}",
            "My Series - 123 - City Sushi",
            None,
            false,
            "My Series - 123 - City Sushi HDTV-720p",
        ),
        (
            SeriesKind::Standard,
            "{Series Title} - S{season:00}E{episode:00} {[Original Title]}",
            "My Series - S15E06 - City Sushi",
            None,
            false,
            "My Series - S15E06",
        ),
        (
            SeriesKind::Daily,
            "{Series Title} - {Air-Date} {[Original Title]}",
            "My Series - 2022-04-28 - City Sushi",
            None,
            false,
            "My Series - 2022-04-28",
        ),
        (
            SeriesKind::Anime,
            "{Series Title} - {absolute:00} {[Original Title]}",
            "My Series - 123 - City Sushi",
            None,
            false,
            "My Series - 123",
        ),
        (
            SeriesKind::Standard,
            "{Series Title} - S{season:00}E{episode:00} {[Original Title]}",
            "My Series - S15E06 - City Sushi",
            None,
            true,
            "My Series - S15E06 [My Series - S15E06 - City Sushi]",
        ),
        (
            SeriesKind::Daily,
            "{Series Title} - {Air-Date} {[Original Title]}",
            "My Series - 2022-04-28 - City Sushi",
            None,
            true,
            "My Series - 2022-04-28 [My Series - 2022-04-28 - City Sushi]",
        ),
        (
            SeriesKind::Anime,
            "{Series Title} - {absolute:00} {[Original Title]}",
            "My Series - 123 - City Sushi",
            None,
            true,
            "My Series - 123 [My Series - 123 - City Sushi]",
        ),
    ];
    for (kind, format, current, scene, is_new, want) in cases {
        let cfg = Config {
            standard_episode: format.into(),
            daily_episode: format.into(),
            anime_episode: format.into(),
            ..Config::default()
        };
        let f = FileInfo {
            scene_name: scene.map(String::from),
            original_filename: Some(current.into()),
            is_new,
            ..file()
        };
        assert_eq!(
            build(&cfg, &my(kind), &[daily_ep.clone()], &f),
            want,
            "{format}"
        );
    }
}

#[test]
fn custom_formats() {
    let mut f = file();
    f.custom_formats = vec!["INTERNAL".into(), "AMZN".into(), "NAME WITH SPACES".into()];
    let cases = [
        ("{Custom Formats}", "INTERNAL AMZN NAME WITH SPACES"),
        ("{Custom Formats:-INTERNAL}", "AMZN NAME WITH SPACES"),
        ("{Custom Formats:-NAME WITH SPACES}", "INTERNAL AMZN"),
        ("{Custom Formats:-INTERNAL,NAME WITH SPACES}", "AMZN"),
        ("{Custom Formats:INTERNAL}", "INTERNAL"),
        ("{Custom Formats:NAME WITH SPACES}", "NAME WITH SPACES"),
        (
            "{Custom Formats:INTERNAL,NAME WITH SPACES}",
            "INTERNAL NAME WITH SPACES",
        ),
        ("{Custom Formats:-}", "{Custom Formats:-}"),
        ("{Custom Formats:}", "{Custom Formats:}"),
        ("{Custom Format}", ""),
        ("{Custom Format:INTERNAL}", "INTERNAL"),
        ("{Custom Format:AMZN}", "AMZN"),
        ("{Custom Format:NAME WITH SPACES}", "NAME WITH SPACES"),
        ("{Custom Format:DOESNOTEXIST}", ""),
        (
            "{Custom Format:INTERNAL} - {Custom Format:AMZN}",
            "INTERNAL - AMZN",
        ),
        (
            "{Custom Format:AMZN} - {Custom Format:INTERNAL}",
            "AMZN - INTERNAL",
        ),
    ];
    for (format, want) in cases {
        assert_eq!(
            build(&std_cfg(format), &south_park(), &[sushi()], &f),
            want,
            "{format}"
        );
    }
    for format in [
        "{Custom Formats}",
        "{Custom Format}",
        "{Custom Format:INTERNAL}",
        "{Custom Format:AMZN}",
    ] {
        assert_eq!(
            build(&std_cfg(format), &south_park(), &[sushi()], &file()),
            "",
            "{format}"
        );
    }
}

fn three() -> Vec<EpisodeInfo> {
    vec![
        ep(15, 6, Some(100), "City Sushi"),
        ep(15, 7, Some(101), "City Sushi"),
        ep(15, 8, Some(102), "City Sushi"),
    ]
}

#[test]
fn multi_episode_styles() {
    let format = "{Series Title} - S{season:00}E{episode:00} - {Episode Title}";
    let eps = three();
    let cases = [
        (
            MultiEpisodeStyle::Extend,
            2,
            "South Park - S15E06-07 - City Sushi",
        ),
        (
            MultiEpisodeStyle::Extend,
            3,
            "South Park - S15E06-07-08 - City Sushi",
        ),
        (
            MultiEpisodeStyle::Duplicate,
            2,
            "South Park - S15E06 - S15E07 - City Sushi",
        ),
        (
            MultiEpisodeStyle::Repeat,
            2,
            "South Park - S15E06E07 - City Sushi",
        ),
        (
            MultiEpisodeStyle::Scene,
            2,
            "South Park - S15E06-E07 - City Sushi",
        ),
        (
            MultiEpisodeStyle::Range,
            3,
            "South Park - S15E06-08 - City Sushi",
        ),
        (
            MultiEpisodeStyle::PrefixedRange,
            3,
            "South Park - S15E06-E08 - City Sushi",
        ),
        (
            MultiEpisodeStyle::Range,
            1,
            "South Park - S15E06 - City Sushi",
        ),
        (
            MultiEpisodeStyle::PrefixedRange,
            1,
            "South Park - S15E06 - City Sushi",
        ),
        (
            MultiEpisodeStyle::Extend,
            1,
            "South Park - S15E06 - City Sushi",
        ),
        (
            MultiEpisodeStyle::Duplicate,
            1,
            "South Park - S15E06 - City Sushi",
        ),
        (
            MultiEpisodeStyle::Repeat,
            1,
            "South Park - S15E06 - City Sushi",
        ),
        (
            MultiEpisodeStyle::Scene,
            1,
            "South Park - S15E06 - City Sushi",
        ),
    ];
    for (style, n, want) in cases {
        let mut cfg = std_cfg(format);
        cfg.multi_episode = style;
        assert_eq!(
            build(&cfg, &south_park(), &eps[..n], &file()),
            want,
            "{style:?} {n}"
        );
    }
    let mut cfg = std_cfg("{Series Title} - {season:0}x{episode:00} - {Episode Title}");
    assert_eq!(
        build(&cfg, &south_park(), &eps, &file()),
        "South Park - 15x06-x08 - City Sushi"
    );
    cfg.standard_episode = "{Series Title} (S{season:00}E{episode:00}) {Episode Title}".into();
    cfg.multi_episode = MultiEpisodeStyle::Range;
    assert_eq!(
        build(&cfg, &south_park(), &eps, &file()),
        "South Park (S15E06-08) City Sushi"
    );
    cfg.standard_episode = "{Series Title} - S{season:00}E{episode:00} - ({Quality Title}, {MediaInfo Full}, {Release Group}) - {Episode Title}".into();
    cfg.multi_episode = MultiEpisodeStyle::Duplicate;
    assert_eq!(
        build(&cfg, &south_park(), &eps[..2], &file()),
        "South Park - S15E06 - S15E07 - (HDTV-720p, , SonarrTest) - City Sushi"
    );
    // Unsorted input is sorted first.
    let mut rev = eps.clone();
    rev.reverse();
    cfg = std_cfg(format);
    assert_eq!(
        build(&cfg, &south_park(), &rev, &file()),
        "South Park - S15E06-E08 - City Sushi"
    );
    // {Episode} alone renders first-last.
    assert_eq!(
        build(&std_cfg("{Episode:00}"), &south_park(), &eps, &file()),
        "06-08"
    );
}

#[test]
fn multi_episode_absolute_styles() {
    let mut s = south_park();
    s.kind = SeriesKind::Anime;
    let eps = three();
    let format = "{Series Title} - {absolute:000} - {Episode Title}";
    let cases = [
        (
            MultiEpisodeStyle::Extend,
            2,
            "South Park - 100-101 - City Sushi",
        ),
        (
            MultiEpisodeStyle::Scene,
            3,
            "South Park - 100-101-102 - City Sushi",
        ),
        (
            MultiEpisodeStyle::Duplicate,
            3,
            "South Park - 100 - 101 - 102 - City Sushi",
        ),
        (
            MultiEpisodeStyle::Range,
            3,
            "South Park - 100-102 - City Sushi",
        ),
        (
            MultiEpisodeStyle::Repeat,
            3,
            "South Park - 100-101-102 - City Sushi",
        ),
        (
            MultiEpisodeStyle::PrefixedRange,
            3,
            "South Park - 100-102 - City Sushi",
        ),
        (MultiEpisodeStyle::Range, 1, "South Park - 100 - City Sushi"),
        (
            MultiEpisodeStyle::PrefixedRange,
            1,
            "South Park - 100 - City Sushi",
        ),
    ];
    for (style, n, want) in cases {
        let cfg = Config {
            anime_episode: format.into(),
            multi_episode: style,
            ..Config::default()
        };
        assert_eq!(build(&cfg, &s, &eps[..n], &file()), want, "{style:?} {n}");
    }
    let cfg = Config {
        anime_episode: "{Series Title} - {season}x{episode:00} - [{absolute:000}] - {Episode Title} - {Quality Title}".into(),
        multi_episode: MultiEpisodeStyle::Duplicate,
        ..Config::default()
    };
    assert_eq!(
        build(&cfg, &s, &eps[..2], &file()),
        "South Park - 15x06 - 15x07 - [100-101] - City Sushi - HDTV-720p"
    );
}

#[test]
fn multi_episode_title_collapse() {
    let pairs = [
        (
            "Hey, Baby, What's Wrong (1)",
            "Hey, Baby, What's Wrong (2)",
            "Hey, Baby, What's Wrong",
        ),
        (
            "Meet the Guys and Girls of Cycle 20 Part 1",
            "Meet the Guys and Girls of Cycle 20 Part 2",
            "Meet the Guys and Girls of Cycle 20",
        ),
        (
            "Meet the Guys and Girls of Cycle 20 Part1",
            "Meet the Guys and Girls of Cycle 20 Part2",
            "Meet the Guys and Girls of Cycle 20",
        ),
        (
            "Meet the Guys and Girls of Cycle 20 Part01",
            "Meet the Guys and Girls of Cycle 20 Part02",
            "Meet the Guys and Girls of Cycle 20",
        ),
        (
            "Meet the Guys and Girls of Cycle 20 Part 01",
            "Meet the Guys and Girls of Cycle 20 Part 02",
            "Meet the Guys and Girls of Cycle 20",
        ),
        (
            "Meet the Guys and Girls of Cycle 20 part 1",
            "Meet the Guys and Girls of Cycle 20 part 2",
            "Meet the Guys and Girls of Cycle 20",
        ),
        (
            "Meet the Guys and Girls of Cycle 20 pt 1",
            "Meet the Guys and Girls of Cycle 20 pt 2",
            "Meet the Guys and Girls of Cycle 20",
        ),
        (
            "Meet the Guys and Girls of Cycle 20 pt. 1",
            "Meet the Guys and Girls of Cycle 20 pt. 2",
            "Meet the Guys and Girls of Cycle 20",
        ),
        ("Part 1", "Part 2", "Part 1 + Part 2"),
    ];
    for (a, b, want) in pairs {
        let eps = [ep(15, 6, None, a), ep(15, 7, None, b)];
        assert_eq!(
            build(&std_cfg("{Episode Title}"), &south_park(), &eps, &file()),
            want,
            "{a}"
        );
    }
    let mut cfg = std_cfg("{Series Title} - S{season:00}E{episode:00} - {Episode Title}");
    cfg.multi_episode = MultiEpisodeStyle::Scene;
    let eps = [ep(15, 6, None, "Hello"), ep(15, 7, None, "World")];
    assert_eq!(
        build(&cfg, &south_park(), &eps, &file()),
        "South Park - S15E06-E07 - Hello + World"
    );
    for (a, b) in [
        ("Episode Title (1)", "Episode Title (2)"),
        ("Episode Title Part 1", "Episode Title Part 2"),
        ("Episode Title", "Episode Title: Part 2"),
    ] {
        let eps = [ep(15, 6, None, a), ep(15, 7, None, b)];
        assert_eq!(
            build(
                &std_cfg("{Episode Title} {Quality Full}"),
                &south_park(),
                &eps,
                &file()
            ),
            "Episode Title HDTV-720p",
            "{a}"
        );
    }
    let eps = [
        ep(15, 6, None, "Surrender Benson"),
        ep(15, 7, None, "Imprisoned Lives"),
    ];
    assert_eq!(
        build(
            &std_cfg("{Episode CleanTitle}"),
            &south_park(),
            &eps,
            &file()
        ),
        "Surrender Benson and Imprisoned Lives"
    );
}
