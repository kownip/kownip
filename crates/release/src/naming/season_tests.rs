//! Sonarr cases, continued: GetSeasonFolderFixture, BuildFilePathFixture,
//! ColonReplacement, ReplaceCharacter, ReservedDeviceName, TruncatedEpisodeTitles,
//! TruncatedReleaseGroup, MediaInfo and the spec §7 empty cases.

use super::episode_tests::{build, ep, file, south_park, std_cfg};
use super::*;

fn season(format: &str, title: &str, number: u32, season_title: Option<&str>) -> String {
    let cfg = Config {
        season_folder: format.into(),
        specials_folder: "MySpecials".into(),
        ..Config::default()
    };
    let s = SeriesInfo {
        title: title.into(),
        ..SeriesInfo::default()
    };
    cfg.season_folder_name(&s, number, season_title)
}

#[test]
fn season_folders() {
    let cases = [
        (
            "{Series.Title}.{season:00}",
            "Venture Bros.",
            1,
            Some("Part 1?"),
            "Venture.Bros.01",
        ),
        (
            "{Series Title} Season {season:00}",
            "Venture Bros.",
            1,
            Some("Part 1?"),
            "Venture Bros. Season 01",
        ),
        (
            "{Series Title} Season {season:00}",
            "Series Title?",
            1,
            Some("Part 1?"),
            "Series Title! Season 01",
        ),
        (
            "Season {season:00} - {Season Title}",
            "Series Title?",
            1,
            Some("Part 1?"),
            "Season 01 - Part 1!",
        ),
        (
            "Season {season:00} - {Season CleanTitle}",
            "Series Title?",
            1,
            Some("Part 1?"),
            "Season 01 - Part 1",
        ),
        (
            "Season {season:00}{ - SeasonTitle}",
            "Series Title",
            1,
            None,
            "Season 01",
        ),
        (
            "Season {season:00} - {Season Title}",
            "Series Title",
            1,
            None,
            "Season 01",
        ),
        (
            "Season {season:00} - {Season CleanTitle}",
            "Series Title",
            1,
            None,
            "Season 01",
        ),
        (
            "Season {season:00}{ - SeasonTitle:10}",
            "Series Title",
            1,
            Some("Partial Title"),
            "Season 01 - Partial...",
        ),
        (
            "Season {season:00}{ - SeasonTitle:-8}",
            "Series Title",
            1,
            Some("Partial Title"),
            "Season 01 - ...Title",
        ),
        (
            "{Series.Title} - Season {Season:00}",
            "Con Game",
            1,
            None,
            "Con_Game - Season 01",
        ),
        (
            "{Series.Title} - Season {Season:00}",
            "Com1 Sat",
            1,
            None,
            "Com1_Sat - Season 01",
        ),
        ("Season {season:00}", "30 Rock", 1, None, "Season 01"),
        ("Season {season}", "30 Rock", 1, None, "Season 1"),
        (
            "ReallyUglySeasonFolder {season}",
            "30 Rock",
            1,
            None,
            "ReallyUglySeasonFolder 1",
        ),
        ("Season {season}", "30 Rock", 0, None, "MySpecials"),
        (
            "{Series Title} Season {season:0}",
            "NCIS: Los Angeles",
            1,
            None,
            "NCIS - Los Angeles Season 1",
        ),
    ];
    for (format, title, number, season_title, want) in cases {
        assert_eq!(
            season(format, title, number, season_title),
            want,
            "{format}"
        );
    }
    // The default specials folder and the defaults themselves.
    let s = SeriesInfo {
        title: "X".into(),
        ..SeriesInfo::default()
    };
    assert_eq!(
        Config::default().season_folder_name(&s, 0, None),
        "Specials"
    );
    assert_eq!(
        Config::default().season_folder_name(&s, 3, None),
        "Season 3"
    );
    assert_eq!(Config::default().series_folder_name(&s), "X");
}

fn with_media(format: &str, m: MediaFacts) -> String {
    let mut f = file();
    f.release_group = None;
    f.media = Some(m);
    build(
        &std_cfg(format),
        &south_park(),
        &[ep(15, 6, Some(100), "City Sushi")],
        &f,
    )
}

/// Spec §7: tokens whose data moss may lack.
#[test]
fn missing_data_renders_empty() {
    let mut f = file();
    f.quality = None;
    f.release_group = None;
    let cases = [
        ("{Quality Full}", ""),
        ("{Quality Title}", ""),
        ("{Quality Proper}", ""),
        ("{Quality Real}", ""),
        ("{MediaInfo Full}", ""),
        ("{MediaInfo VideoCodec}", ""),
        ("{MediaInfo VideoBitDepth}", ""),
        ("{MediaInfo AudioChannels}", ""),
        ("{MediaInfo VideoDynamicRangeType}", ""),
        ("{Custom Formats}", ""),
        ("{Release Hash}", ""),
        ("{Original Title}", ""),
        ("{[Release Group]}", ""),
        ("{Air Date}", "Unknown"),
        ("{ImdbId}", ""),
        ("{TvdbId}", "1"),
    ];
    for (format, want) in cases {
        let mut f = f.clone();
        f.is_new = false;
        let got = build(
            &std_cfg(&format!("S{{season:00}}E{{episode:00}} {format}")),
            &south_park(),
            &[ep(1, 2, None, "t")],
            &f,
        );
        assert_eq!(got.trim_start_matches("S01E02").trim(), want, "{format}");
    }
    // Partial media facts: bit depth 8, the rest empty.
    let partial = MediaFacts::default();
    assert_eq!(
        with_media("{MediaInfo VideoBitDepth}", partial.clone()),
        "8"
    );
    assert_eq!(with_media("{MediaInfo AudioChannels}", partial.clone()), "");
    assert_eq!(with_media("{MediaInfo AudioCodec}", partial.clone()), "");
    assert_eq!(with_media("{MediaInfo AudioLanguages}", partial), "");
}
