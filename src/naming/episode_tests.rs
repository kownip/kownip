//! Sonarr episode-file cases ported from `NzbDrone.Core.Test/OrganizerTests/
//! FileNameBuilderTests` (FileNameBuilderFixture, MultiEpisodeFixture,
//! AbsoluteEpisodeFormatFixture, OriginalTitleFixture, CustomFormatsFixture,
//! EpisodeTitleCollapseFixture, MultiEpisodeTitleFixture,
//! TruncatedEpisodeTitlesFixture, TruncatedReleaseGroupFixture).

use super::*;

pub(super) fn south_park() -> SeriesInfo {
    SeriesInfo {
        title: "South Park".into(),
        tvdb: Some(1),
        ..SeriesInfo::default()
    }
}

pub(super) fn ep(season: u32, number: u32, absolute: Option<u32>, title: &str) -> EpisodeInfo {
    EpisodeInfo {
        season,
        number,
        absolute,
        air_date: None,
        title: title.into(),
    }
}

pub(super) fn sushi() -> EpisodeInfo {
    ep(15, 6, Some(100), "City Sushi")
}

pub(super) fn hdtv() -> QualityName {
    QualityName {
        title: "HDTV-720p".into(),
        version: 1,
        real: 0,
        anime: false,
    }
}

/// `new EpisodeFile { Quality = HDTV720p, ReleaseGroup = "SonarrTest" }`;
/// its `Id` is 0, so it counts as new.
pub(super) fn file() -> FileInfo {
    FileInfo {
        quality: Some(hdtv()),
        release_group: Some("SonarrTest".into()),
        is_new: true,
        ..FileInfo::default()
    }
}

pub(super) fn std_cfg(format: &str) -> Config {
    Config {
        standard_episode: format.into(),
        ..Config::default()
    }
}

pub(super) fn build(cfg: &Config, s: &SeriesInfo, eps: &[EpisodeInfo], f: &FileInfo) -> String {
    cfg.episode_file_name(s, eps, f, 0, &Limits::default())
        .unwrap()
}

fn one(format: &str) -> String {
    build(&std_cfg(format), &south_park(), &[sushi()], &file())
}

fn proper() -> FileInfo {
    let mut f = file();
    f.quality.as_mut().unwrap().version = 2;
    f
}

fn real() -> FileInfo {
    let mut f = file();
    f.quality.as_mut().unwrap().real = 1;
    f
}

#[test]
fn simple_patterns() {
    let cases = [
        ("{Series Title}", "South Park"),
        ("{Series_Title}", "South_Park"),
        ("{Series.Title}", "South.Park"),
        ("{Series-Title}", "South-Park"),
        ("{SERIES TITLE}", "SOUTH PARK"),
        ("{sErIES-tItLE}", "South-Park"),
        ("{series title}", "south park"),
        ("{Episode Title}", "City Sushi"),
        ("{ePisOde-TitLe}", "City-Sushi"),
        ("{Quality Title}", "HDTV-720p"),
        ("{Release Group}", "SonarrTest"),
        ("{Quality Title} {Quality Proper}", "HDTV-720p"),
        (
            "{Series Title} - S{season:00}E{episode:00} - {Episode Title} [{Quality Title}]",
            "South Park - S15E06 - City Sushi [HDTV-720p]",
        ),
        ("Some Escaped {{ String", "Some Escaped { String"),
        ("Some Escaped }} String", "Some Escaped } String"),
        (
            "Some Escaped {{Series Title}} String",
            "Some Escaped {Series Title} String",
        ),
        (
            "Some Escaped {{{Series Title}}} String",
            "Some Escaped {South Park} String",
        ),
        (
            "{Series.Title}.S{season:00}E{episode:00}.{absolute:00}.{Episode.Title}",
            "South.Park.S15E06.City.Sushi",
        ),
        (
            "{Series.Title}.S{season:00}E{episode:00}{_Episode.Title_}{Quality.Title}",
            "South.Park.S15E06_City.Sushi_HDTV-720p",
        ),
        (
            "{Series.Title}.S{season:00}.E{episode:00}.{Episode.Title}",
            "South.Park.S15.E06.City.Sushi",
        ),
        (
            "{Series Title} - S{season:00} E{episode:00} - {Episode Title}",
            "South Park - S15 E06 - City Sushi",
        ),
        (
            "{Series Title} - S{season:00}E{episode:00} [{Quality Title}] {[Quality Proper]}",
            "South Park - S15E06 [HDTV-720p]",
        ),
        (
            "{Series Title} - S{season:00}E{episode:00} [{Quality Full}]",
            "South Park - S15E06 [HDTV-720p]",
        ),
        (
            "{Series.Title}.S{season:00}.E{episode:00}...{Episode.CleanTitle}",
            "South.Park.S15.E06...City.Sushi",
        ),
        ("{Release Hash}", ""),
        ("{Unknown Token}", ""),
    ];
    for (format, want) in cases {
        assert_eq!(one(format), want, "{format}");
    }
}

#[test]
fn escaped_token_in_title_stays_literal() {
    let mut s = south_park();
    s.title = "My {Quality Full} Title".into();
    let got = build(
        &std_cfg("Some Unescaped {Series Title} String"),
        &s,
        &[sushi()],
        &file(),
    );
    assert_eq!(got, "Some Unescaped My {Quality Full} Title String");
}

#[test]
fn clean_title_token() {
    let mut s = south_park();
    s.title = "South Park (1997)".into();
    assert_eq!(
        build(&std_cfg("{Series.CleanTitle}"), &s, &[sushi()], &file()),
        "South.Park.1997"
    );
}

#[test]
fn season_and_episode_numbers() {
    let e = ep(1, 6, Some(100), "City Sushi");
    let cases = [
        ("{season}x{episode}", "1x6"),
        ("{season:00}x{episode}", "01x6"),
        ("{season}x{episode:00}", "1x06"),
        ("{Season}", "1"),
        ("{Season:000}", "001"),
        ("{Episode:00}", "06"),
    ];
    for (format, want) in cases {
        assert_eq!(
            build(
                &std_cfg(format),
                &south_park(),
                std::slice::from_ref(&e),
                &file()
            ),
            want,
            "{format}"
        );
    }
}

#[test]
fn quality_revisions() {
    let cases = [
        ("{Quality Proper}", proper(), "Proper"),
        ("{Quality Real}", real(), "REAL"),
        (
            "{Series Title} - S{season:00}E{episode:00} [{Quality Title}] {[Quality Proper]}",
            proper(),
            "South Park - S15E06 [HDTV-720p] [Proper]",
        ),
        (
            "{Series Title} - S{season:00}E{episode:00} [{Quality Full}]",
            proper(),
            "South Park - S15E06 [HDTV-720p Proper]",
        ),
        (
            "{Series Title} - S{season:00}E{episode:00} [{Quality Full}]",
            real(),
            "South Park - S15E06 [HDTV-720p REAL]",
        ),
    ];
    for (format, f, want) in cases {
        assert_eq!(
            build(&std_cfg(format), &south_park(), &[sushi()], &f),
            want,
            "{format}"
        );
    }
}

#[test]
fn anime_proper_is_version() {
    let mut s = south_park();
    s.kind = SeriesKind::Anime;
    let cfg = Config {
        anime_episode: "{Quality Proper}".into(),
        ..Config::default()
    };
    assert_eq!(build(&cfg, &s, &[sushi()], &proper()), "v2");
    let mut f = proper();
    f.quality.as_mut().unwrap().anime = true;
    assert_eq!(
        build(&std_cfg("{Quality Proper}"), &south_park(), &[sushi()], &f),
        "v2"
    );
}

#[test]
fn separators_trimmed_when_proper_missing() {
    for sep in [' ', '-', '.', '_'] {
        let end = format!("{{Quality{sep}Title}}{sep}{{Quality{sep}Proper}}");
        assert_eq!(one(&end), "HDTV-720p", "{end}");
        let mid =
            format!("{{Quality{sep}Title}}{sep}{{Quality{sep}Proper}}{sep}{{Episode{sep}Title}}");
        assert_eq!(one(&mid), format!("HDTV-720p{sep}City{sep}Sushi"), "{mid}");
    }
}

#[test]
fn affixes_dropped_when_value_empty() {
    let e = ep(15, 6, Some(100), "");
    let got = build(
        &std_cfg("{Series.Title}.S{season:00}E{episode:00}{_Episode.Title_}"),
        &south_park(),
        &[e],
        &file(),
    );
    assert_eq!(got, "South.Park.S15E06");
}

#[test]
fn daily_format_and_air_date() {
    let mut s = south_park();
    s.title = "The Daily Show with Jon Stewart".into();
    s.kind = SeriesKind::Daily;
    let mut e = ep(1, 5, None, "Kristen Stewart");
    e.air_date = Some("2012-12-13".into());
    let mut cfg = Config {
        daily_episode: "{Series Title} - {air-date} - {Episode Title}".into(),
        ..Config::default()
    };
    assert_eq!(
        build(&cfg, &s, std::slice::from_ref(&e), &file()),
        "The Daily Show with Jon Stewart - 2012-12-13 - Kristen Stewart"
    );
    cfg.daily_episode = "{Series Title} - {Air.Date} - {Episode Title}".into();
    assert_eq!(
        build(&cfg, &s, std::slice::from_ref(&e), &file()),
        "The Daily Show with Jon Stewart - 2012.12.13 - Kristen Stewart"
    );
    cfg.daily_episode = "{Series Title} - {Air Date} - {Episode Title}".into();
    assert_eq!(
        build(&cfg, &s, std::slice::from_ref(&e), &file()),
        "The Daily Show with Jon Stewart - 2012 12 13 - Kristen Stewart"
    );
    // A special uses the standard format.
    let mut special = e.clone();
    special.season = 0;
    cfg.standard_episode = "{Series Title} - S{season:00}E{episode:00} - {Episode Title}".into();
    assert_eq!(
        build(&cfg, &s, &[special], &file()),
        "The Daily Show with Jon Stewart - S00E05 - Kristen Stewart"
    );
    // No air date gives Unknown.
    cfg.daily_episode = "{Series Title} - {Air-Date} - {Episode Title}".into();
    e.air_date = None;
    assert_eq!(
        build(&cfg, &s, &[e], &file()),
        "The Daily Show with Jon Stewart - Unknown - Kristen Stewart"
    );
}

#[test]
fn episode_title_trimming_and_periods() {
    let mut cfg = std_cfg("{Episode Title}");
    assert_eq!(
        build(
            &cfg,
            &south_park(),
            &[ep(15, 6, None, "City Sushi (1)")],
            &file()
        ),
        "City Sushi (1)"
    );
    cfg.standard_episode = "{Series Title} - S{season:00}E{episode:00} - {Episode Title}".into();
    cfg.multi_episode = MultiEpisodeStyle::Scene;
    let rock = SeriesInfo {
        title: "30 Rock".into(),
        ..SeriesInfo::default()
    };
    for title in ["Part 1.", "Part 1?"] {
        assert_eq!(
            build(&cfg, &rock, &[ep(6, 6, None, title)], &file()),
            "30 Rock - S06E06 - Part 1"
        );
    }
    cfg.standard_episode = "{Series.Title}.S{season:00}E{episode:00}.{Episode.Title}".into();
    for title in ["Chicago P.D.", "Chicago P.D.."] {
        let s = SeriesInfo {
            title: title.into(),
            ..SeriesInfo::default()
        };
        assert_eq!(
            build(&cfg, &s, &[ep(6, 6, None, "Part 1")], &file()),
            "Chicago.P.D.S06E06.Part.1"
        );
    }
}

#[test]
fn anime_numbering() {
    let mut s = south_park();
    s.kind = SeriesKind::Anime;
    let cases = [
        ("{Series.Title}.S{season:00}E{episode:00}.{absolute:00}.{Episode.Title}", "South.Park.S15E06.100.City.Sushi"),
        ("{Series.Title}.S{season:00}E{episode:00}.{Episode.Title}", "South.Park.S15E06.City.Sushi"),
        ("{Series.Title}.{absolute:00}.{Episode.Title}", "South.Park.100.City.Sushi"),
        (
            "{Series.Title}.{season}x{episode:00}.{absolute:000}\\{Series.Title}.S{season:00}E{episode:00}.{absolute:00}.{Episode.Title}",
            "South.Park.15x06.100/South.Park.S15E06.100.City.Sushi",
        ),
        (
            "{Series Title} Season {season:0000} Episode {episode:0000}\\{Series.Title}.S{season:00}E{episode:00}.{absolute:00}.{Episode.Title}",
            "South Park Season 0015 Episode 0006/South.Park.S15E06.100.City.Sushi",
        ),
        ("[{Release Group}]{Series.CleanTitle}.{absolute:000}", "[SonarrTest]South.Park.100"),
    ];
    for (format, want) in cases {
        let cfg = Config {
            anime_episode: format.into(),
            ..Config::default()
        };
        assert_eq!(build(&cfg, &s, &[sushi()], &file()), want, "{format}");
    }
    // No absolute number: the standard format.
    let cfg = Config {
        standard_episode: "{Series Title} - {season:0}x{episode:00} - {Episode Title}".into(),
        anime_episode: "{Series Title} - {absolute:000} - {Episode Title}".into(),
        ..Config::default()
    };
    assert_eq!(
        build(&cfg, &s, &[ep(15, 6, None, "City Sushi")], &file()),
        "South Park - 15x06 - City Sushi"
    );
}

#[test]
fn absolute_format_selection() {
    let anime = SeriesInfo {
        title: "Anime Series".into(),
        kind: SeriesKind::Anime,
        ..SeriesInfo::default()
    };
    let mut f = file();
    f.is_new = false;
    let with = ep(15, 6, Some(100), "City Sushi");
    let without = ep(15, 6, None, "City Sushi");
    let cases = [
        (
            "{Series Title} S{season:00}E{episode:00}",
            "{Series Title} {absolute:00} [{ReleaseGroup}]",
            &without,
            "Anime Series S15E06",
        ),
        (
            "{Series Title} S{season:00}E{episode:00}",
            "{Series Title} {absolute:00} [{ReleaseGroup}]",
            &with,
            "Anime Series 100 [SonarrTest]",
        ),
        (
            "{Series Title} S{season:00}E{episode:00}",
            "{Series Title} S{season:00}E{episode:00} [{ReleaseGroup}]",
            &with,
            "Anime Series S15E06 [SonarrTest]",
        ),
        (
            "{Series Title} S{season:00}E{episode:00} - {absolute:00}",
            "{Series Title} {absolute:00} [{ReleaseGroup}]",
            &without,
            "Anime Series S15E06",
        ),
    ];
    for (standard, anime_fmt, e, want) in cases {
        let cfg = Config {
            standard_episode: standard.into(),
            anime_episode: anime_fmt.into(),
            ..Config::default()
        };
        assert_eq!(
            build(&cfg, &anime, std::slice::from_ref(e), &f),
            want,
            "{anime_fmt}"
        );
    }
    let mut cfg = Config {
        anime_episode: "{Series Title} S{season:00}E{episode:00}".into(),
        ..Config::default()
    };
    assert!(!cfg.requires_absolute_episode_number());
    cfg.anime_episode = "{Series Title} {absolute:00}".into();
    assert!(cfg.requires_absolute_episode_number());
}

#[test]
fn requires_episode_title() {
    let mut cfg = std_cfg("{Series Title} S{season:00}E{episode:00}");
    assert!(!cfg.requires_episode_title(&south_park(), &[sushi()]));
    cfg = Config::default();
    assert!(cfg.requires_episode_title(&south_park(), &[sushi()]));
}

#[test]
fn release_group_default() {
    let mut f = file();
    f.release_group = None;
    assert_eq!(
        build(&std_cfg("{Release Group}"), &south_park(), &[sushi()], &f),
        "Sonarr"
    );
    for format in [
        "{Episode Title}{-Release Group}",
        "{Episode Title}{ Release Group}",
        "{Episode Title}{ [Release Group]}",
    ] {
        assert_eq!(
            build(&std_cfg(format), &south_park(), &[sushi()], &f),
            "City Sushi",
            "{format}"
        );
    }
    let mut cfg = std_cfg("{Release Group}");
    cfg.episode_default_group = "moss".into();
    assert_eq!(build(&cfg, &south_park(), &[sushi()], &f), "moss");
    for group in ["0SEC", "2HD", "IMMERSE"] {
        f.release_group = Some(group.into());
        assert_eq!(
            build(&std_cfg("{Release Group}"), &south_park(), &[sushi()], &f),
            group
        );
    }
}

#[test]
fn original_title_and_filename() {
    let rock = SeriesInfo {
        title: "30 Rock".into(),
        ..SeriesInfo::default()
    };
    let mut f = file();
    f.scene_name = Some("30.Rock.S01E01.xvid-LOL".into());
    f.original_filename = Some("30 Rock - S01E01 - Test".into());
    let cases = [
        (
            "{Series Title} - {Original Title}",
            "30 Rock - 30.Rock.S01E01.xvid-LOL",
        ),
        ("{Original Title}", "30.Rock.S01E01.xvid-LOL"),
        ("{Original Filename}", "30 Rock - S01E01 - Test"),
    ];
    for (format, want) in cases {
        assert_eq!(
            build(&std_cfg(format), &rock, &[sushi()], &f),
            want,
            "{format}"
        );
    }
    f.scene_name = None;
    f.original_filename = Some("existing.file".into());
    assert_eq!(
        build(&std_cfg("{Original Title}"), &rock, &[sushi()], &f),
        "existing.file"
    );
    // The scene name passes through CleanFileName.
    f.scene_name = Some("30.Rock.S01E01.xvid:LOL".into());
    assert_eq!(
        build(&std_cfg("{Original Title}"), &rock, &[sushi()], &f),
        "30.Rock.S01E01.xvid-LOL"
    );
}
