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

#[test]
fn colon_replacement() {
    let cases = [
        ("CSI: Vegas", ColonFormat::Smart, "CSI - Vegas"),
        ("CSI: Vegas", ColonFormat::Dash, "CSI- Vegas"),
        ("CSI: Vegas", ColonFormat::Delete, "CSI Vegas"),
        ("CSI: Vegas", ColonFormat::SpaceDash, "CSI - Vegas"),
        ("CSI: Vegas", ColonFormat::SpaceDashSpace, "CSI - Vegas"),
        ("Series:Title", ColonFormat::Smart, "Series-Title"),
        ("Series:Title", ColonFormat::Dash, "Series-Title"),
        ("Series:Title", ColonFormat::Delete, "SeriesTitle"),
        ("Series:Title", ColonFormat::SpaceDash, "Series -Title"),
        (
            "Series:Title",
            ColonFormat::SpaceDashSpace,
            "Series - Title",
        ),
        (
            "Series: Title",
            ColonFormat::Custom("\u{a789}".into()),
            "Series\u{a789} Title",
        ),
        (
            "Series: Title",
            ColonFormat::Custom("∶".into()),
            "Series∶ Title",
        ),
    ];
    for (title, colon, want) in cases {
        let mut cfg = std_cfg("{Series Title}");
        cfg.colon = colon.clone();
        let s = SeriesInfo {
            title: title.into(),
            ..south_park()
        };
        assert_eq!(
            build(
                &cfg,
                &s,
                &[ep(1, 1, None, "What Happens in Vegas")],
                &file()
            ),
            want,
            "{title} {colon:?}"
        );
    }
}

#[test]
fn illegal_characters() {
    let cases = [
        (
            "CSI: Crime Scene Investigation",
            "CSI - Crime Scene Investigation",
            "CSI Crime Scene Investigation",
        ),
        ("Code:Breaker", "Code-Breaker", "CodeBreaker"),
        ("Back Slash\\", "Back Slash+", "Back Slash"),
        ("Forward Slash/", "Forward Slash+", "Forward Slash"),
        ("Greater Than>", "Greater Than", "Greater Than"),
        ("Less Than<", "Less Than", "Less Than"),
        ("Question Mark?", "Question Mark!", "Question Mark"),
        ("Aster*sk", "Aster-sk", "Astersk"),
        (
            "Colon: Two Periods",
            "Colon - Two Periods",
            "Colon Two Periods",
        ),
        ("Pipe|", "Pipe", "Pipe"),
        ("Quotes\"", "Quotes", "Quotes"),
    ];
    for (title, replaced, removed) in cases {
        let s = SeriesInfo {
            title: title.into(),
            ..south_park()
        };
        let mut cfg = std_cfg("{Series Title}");
        assert_eq!(
            build(&cfg, &s, &[ep(1, 1, None, "x")], &file()),
            replaced,
            "{title}"
        );
        cfg.replace_illegal = false;
        assert_eq!(
            build(&cfg, &s, &[ep(1, 1, None, "x")], &file()),
            removed,
            "{title}"
        );
    }
    for (title, want) in [
        ("Con Game", "Con_Game - S15E06"),
        ("Com1 Sat", "Com1_Sat - S15E06"),
    ] {
        let s = SeriesInfo {
            title: title.into(),
            ..south_park()
        };
        let got = build(
            &std_cfg("{Series.Title} - S{Season:00}E{Episode:00}"),
            &s,
            &[ep(15, 6, None, "x")],
            &file(),
        );
        assert_eq!(got, want);
    }
}

fn truncation_eps() -> Vec<EpisodeInfo> {
    let titles = [
        "Episode Title 1",
        "Another Episode Title",
        "Yet Another Episode Title",
        "Yet Another Episode Title Take 2",
        "Yet Another Episode Title Take 3",
        "Yet Another Episode Title Take 4",
        "A Really Really Really Really Long Episode Title",
    ];
    titles
        .iter()
        .enumerate()
        .map(|(i, t)| ep(1, i as u32 + 1, None, t))
        .collect()
}

#[test]
fn episode_title_truncation() {
    let lorem = "Lorem ipsum dolor sit amet, consectetur adipiscing elit Maecenas et magna sem Morbi vitae volutpat quam, id porta arcu Orci varius natoque penatibus et magnis dis parturient montes";
    let lorem_long = format!("{lorem} nascetur ridiculus musu Cras vestibulum");
    let mut cfg =
        std_cfg("{Series Title} - S{season:00}E{episode:00} - {Episode Title} {Quality Full}");
    cfg.multi_episode = MultiEpisodeStyle::Extend;
    let series = |t: &str| SeriesInfo {
        title: t.into(),
        ..south_park()
    };
    let eps = truncation_eps();
    let mut bluray = file();
    bluray.quality.as_mut().unwrap().title = "Bluray-1080p".into();
    bluray.extension = ".mkv".into();
    let long = "This title has to be 197 characters in length, combined with the series title, quality and episode number it becomes 254ish and the extension puts it above the 255 limit and triggers the truncation";
    let got = build(
        &cfg,
        &series("The Fantastic Life of Mr. Sisko"),
        &[ep(2, 18, None, long)],
        &bluray,
    );
    assert_eq!(got, "The Fantastic Life of Mr. Sisko - S02E18 - This title has to be 197 characters in length, combined with the series title, quality and episode number it becomes 254ish and the extension puts it above the 255 limit and triggers the trunc... Bluray-1080p");
    let got = build(&cfg, &series("Series Title"), &eps, &file());
    assert_eq!(got, "Series Title - S01E01-02-03-04-05-06-07 - Episode Title 1...A Really Really Really Really Long Episode Title HDTV-720p");
    let got = build(&cfg, &series(lorem), &eps, &file());
    assert_eq!(
        got,
        format!("{lorem} - S01E01-02-03-04-05-06-07 - Episode Title 1... HDTV-720p")
    );
    let got = build(&cfg, &series(&lorem_long), &eps[..1], &file());
    assert_eq!(
        got,
        format!("{lorem_long} - S01E01 - Episode Ti... HDTV-720p")
    );
    let accented = lorem_long.replacen("Lorem", "Lor\u{e9}m", 1);
    let got = build(&cfg, &series(&accented), &eps[..1], &file());
    assert_eq!(got, format!("{accented} - S01E01 - Episode T... HDTV-720p"));
    assert!(got.len() <= 255);
    let got = build(
        &cfg,
        &series(&lorem_long),
        &[ep(1, 1, None, "Episod\u{e9} Title")],
        &file(),
    );
    assert_eq!(
        got,
        format!("{lorem_long} - S01E01 - Episod\u{e9} T... HDTV-720p")
    );
    let got = build(
        &cfg,
        &series(&lorem_long),
        &[ep(1, 1, None, "Episode T\u{e9}tle")],
        &file(),
    );
    assert_eq!(
        got,
        format!("{lorem_long} - S01E01 - Episode T... HDTV-720p")
    );
    // A season path eats into the budget; Windows limits too.
    let path = cfg
        .episode_file_name(
            &series("Series Title"),
            &eps,
            &file(),
            4000,
            &Limits::default(),
        )
        .unwrap();
    assert_eq!(
        path,
        "Series Title - S01E01-02-03-04-05-06-07 - Episode Title 1... HDTV-720p"
    );
    let win = cfg
        .episode_file_name(
            &series("Series Title"),
            &eps,
            &file(),
            190,
            &Limits::windows(),
        )
        .unwrap();
    assert_eq!(
        win,
        "Series Title - S01E01-02-03-04-05-06-07 - Episode Title... HDTV-720p"
    );
    // `{Episode Title:N}` caps the budget.
    let capped = build(
        &std_cfg("{Episode Title:10}"),
        &series("x"),
        &eps[..1],
        &file(),
    );
    assert_eq!(capped, "Episode...");
}

#[test]
fn release_group_truncation() {
    let mut f = file();
    f.quality.as_mut().unwrap().title = "Bluray-1080p".into();
    f.extension = ".mkv".into();
    f.release_group = Some("IWishIWasALittleBitTallerIWishIWasABallerIWishIHadAGirlWhoLookedGoodIWouldCallHerIWishIHadARabbitInAHatWithABatAndASixFourImpala".into());
    let s = SeriesInfo {
        title: "The Fantastic Life of Mr. Sisko".into(),
        ..south_park()
    };
    let cases = [
        ("{ReleaseGroup:12}", "The Fantastic Life of Mr. Sisko - S01E01 - Episode Title 1 Bluray-1080p-IWishIWas..."),
        ("{ReleaseGroup:-17}", "The Fantastic Life of Mr. Sisko - S01E01 - Episode Title 1 Bluray-1080p-...ASixFourImpala"),
    ];
    for (group, want) in cases {
        let mut cfg = std_cfg(&format!("{{Series Title}} - S{{season:00}}E{{episode:00}} - {{Episode Title}} {{Quality Full}}-{group}"));
        cfg.multi_episode = MultiEpisodeStyle::Extend;
        assert_eq!(
            build(&cfg, &s, &[ep(1, 1, None, "Episode Title 1")], &f),
            want
        );
    }
}

fn media(subs: &[&str], audio: &[&str]) -> MediaFacts {
    MediaFacts {
        video_codec: Some("h264".into()),
        audio_codec: Some("dts".into()),
        audio_channels: Some(6),
        bit_depth: Some(8),
        audio_languages: audio.iter().map(|s| s.to_string()).collect(),
        subtitle_languages: subs.iter().map(|s| s.to_string()).collect(),
        ..MediaFacts::default()
    }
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

#[test]
fn mediainfo_through_episode() {
    let full = "{Series.Title}.S{season:00}E{episode:00}.{Episode.Title}.{MEDIAINFO.FULL}";
    assert_eq!(
        with_media(full, media(&["eng", "spa", "ita"], &["eng", "spa"])),
        "South.Park.S15E06.City.Sushi.H264.DTS[EN+ES].[EN+ES+IT]"
    );
    assert_eq!(
        with_media(full, media(&["eng", "spa", "ita"], &["eng"])),
        "South.Park.S15E06.City.Sushi.H264.DTS.[EN+ES+IT]"
    );
    let codes = [
        ("nob", "NB"),
        ("swe", "SV"),
        ("zho", "ZH"),
        ("chi", "ZH"),
        ("fre", "FR"),
        ("rum", "RO"),
        ("per", "FA"),
        ("ger", "DE"),
        ("gsw", "DE"),
        ("cze", "CS"),
        ("ice", "IS"),
        ("dut", "NL"),
        ("nor", "NO"),
        ("geo", "KA"),
        ("kat", "KA"),
        ("gle", "GA"),
    ];
    for (code, want) in codes {
        assert_eq!(
            with_media(full, media(&[code], &["eng"])),
            format!("South.Park.S15E06.City.Sushi.H264.DTS.[{want}]"),
            "{code}"
        );
    }
    // Sonarr has no khk/mvf mapping: they stay as written.
    assert_eq!(
        with_media("{MediaInfo SubtitleLanguages}", media(&["khk"], &["eng"])),
        "[khk]"
    );
    for (audio, want) in [("eng", ""), ("eng/deu", "[EN+DE]")] {
        let a: Vec<&str> = audio.split('/').collect();
        assert_eq!(
            with_media("{MediaInfo AudioLanguages}", media(&["eng"], &a)),
            want
        );
    }
    for (audio, want) in [("eng", "[EN]"), ("eng/deu", "[EN+DE]")] {
        let a: Vec<&str> = audio.split('/').collect();
        assert_eq!(
            with_media("{MediaInfo AudioLanguagesAll}", media(&["eng"], &a)),
            want
        );
    }
    let subs = [
        ("eng/deu", "", "[EN+DE]"),
        ("eng/nld/deu", "", "[EN+NL+DE]"),
        ("eng/deu", ":DE", "[DE]"),
        ("eng/nld/deu", ":EN+NL", "[EN+NL]"),
        ("eng/nld/deu", ":NL+EN", "[NL+EN]"),
        ("eng/nld/deu", ":-NL", "[EN+DE]"),
        ("eng/nld/deu", ":DE+", "[DE+-]"),
        ("eng/nld/deu", ":DE+NO.", "[DE]."),
        ("eng/nld/deu", ":-EN-", "[NL+DE]-"),
    ];
    for (langs, filter, want) in subs {
        let s: Vec<&str> = langs.split('/').collect();
        let format = format!("{{MediaInfo SubtitleLanguages{filter}}}End");
        assert_eq!(
            with_media(&format, media(&s, &["eng"])),
            format!("{want}End"),
            "{filter}"
        );
    }
    let hdr = [
        (None, "South.Park.S15E06.City.Sushi"),
        (Some("HLG"), "South.Park.S15E06.City.Sushi.HDR"),
        (Some("HDR10"), "South.Park.S15E06.City.Sushi.HDR"),
    ];
    for (h, want) in hdr {
        let mut m = media(&["eng"], &["eng"]);
        m.hdr_format = h.map(String::from);
        assert_eq!(with_media("{Series.Title}.S{season:00}E{episode:00}.{Episode.Title}.{MediaInfo VideoDynamicRange}", m), want);
    }
    let mut m = media(&["eng"], &["eng"]);
    m.multi_view = true;
    assert_eq!(with_media("{MediaInfo 3D}", m), "", "3D is Radarr-only");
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

#[test]
fn errors() {
    let cfg = std_cfg("");
    let s = south_park();
    let eps = [ep(1, 1, None, "x")];
    let err = cfg.episode_file_name(&s, &eps, &file(), 0, &Limits::default());
    assert_eq!(err, Err(NameError::EmptyFormat("Standard")));
    assert_eq!(
        err.unwrap_err().to_string(),
        "Standard episode format cannot be empty"
    );
    let cfg = Config::default();
    assert_eq!(
        cfg.episode_file_name(&s, &[], &file(), 0, &Limits::default()),
        Err(NameError::NoEpisodes)
    );
    let daily = Config {
        daily_episode: " ".into(),
        ..Config::default()
    };
    let ds = SeriesInfo {
        kind: SeriesKind::Daily,
        ..south_park()
    };
    assert_eq!(
        daily.episode_file_name(&ds, &eps, &file(), 0, &Limits::default()),
        Err(NameError::EmptyFormat("Daily"))
    );
    let anime = Config {
        anime_episode: String::new(),
        ..Config::default()
    };
    let an = SeriesInfo {
        kind: SeriesKind::Anime,
        ..south_park()
    };
    assert_eq!(
        anime.episode_file_name(&an, &eps, &file(), 0, &Limits::default()),
        Err(NameError::EmptyFormat("Anime"))
    );
}

#[test]
fn default_formats() {
    let cfg = Config::default();
    let mut f = file();
    f.release_group = None;
    let got = build(&cfg, &south_park(), &[ep(15, 6, None, "City Sushi")], &f);
    assert_eq!(got, "South Park - S15E06 - City Sushi HDTV-720p");
}
