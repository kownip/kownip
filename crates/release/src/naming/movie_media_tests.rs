//! Radarr cases, continued: EditionTagsFixture, IdFixture, GetMovieFolderFixture,
//! MovieTitleFirstCharacterFixture, ReservedDeviceNameFixture,
//! TruncatedMovieTitleFixture, TruncatedReleaseGroupFixture and the MediaInfo
//! cases of FileNameBuilderFixture.

use super::movie_tests::{file, folder, movie, name};
use super::*;

#[test]
fn edition_tags() {
    let m = MovieInfo {
        title: "Movie Title".into(),
        ..MovieInfo::default()
    };
    let with = |e: &str| FileInfo {
        edition: Some(e.into()),
        ..file()
    };
    assert_eq!(
        name("{Movie Title} [{Edition Tags}]", &m, &with("Uncut")),
        "Movie Title [Uncut]"
    );
    assert_eq!(
        name("{Movie Title} {{Edition Tags}}", &m, &with("Uncut")),
        "Movie Title {Uncut}"
    );
    assert_eq!(
        name(
            "{Movie Title} {{edition-{Edition Tags}}}",
            &m,
            &with("Uncut")
        ),
        "Movie Title {{edition-Uncut}}"
    );
    assert_eq!(
        name("{Movie Title} {edition-{Edition Tags}}", &m, &with("Uncut")),
        "Movie Title {edition-Uncut}"
    );
    for format in [
        "{Movie Title} {Edition Tags}",
        "{Movie Title} {{Edition Tags}}",
        "{Movie Title} {edition-{Edition Tags}}",
        "{Movie Title} {{edition-{Edition Tags}}}",
    ] {
        assert_eq!(name(format, &m, &with("")), "Movie Title", "{format}");
        assert_eq!(name(format, &m, &file()), "Movie Title", "{format}");
    }
    assert_eq!(
        name("{Movie Title} [{Edition Tags}]", &m, &file()),
        "Movie Title []"
    );
    let t = "{Movie Title} [{Edition Tags}]";
    let l = "{Movie Title} [{edition tags}]";
    let u = "{Movie Title} [{EDITION TAGS}]";
    let cases = [
        (
            "1st anniversary edition",
            t,
            "Movie Title [1st Anniversary Edition]",
        ),
        (
            "2nd Anniversary edition",
            t,
            "Movie Title [2nd Anniversary Edition]",
        ),
        (
            "3rd anniversary Edition",
            t,
            "Movie Title [3rd Anniversary Edition]",
        ),
        (
            "4th anNiverSary eDitIOn",
            t,
            "Movie Title [4th Anniversary Edition]",
        ),
        (
            "5th anniversary edition",
            t,
            "Movie Title [5th Anniversary Edition]",
        ),
        (
            "6th anNiverSary EDITION",
            t,
            "Movie Title [6th Anniversary Edition]",
        ),
        (
            "7TH anniversary edition",
            t,
            "Movie Title [7th Anniversary Edition]",
        ),
        (
            "8Th anniversary edition",
            t,
            "Movie Title [8th Anniversary Edition]",
        ),
        (
            "9tH anniversary edition",
            t,
            "Movie Title [9th Anniversary Edition]",
        ),
        (
            "10th anniversary edition",
            l,
            "Movie Title [10th anniversary edition]",
        ),
        (
            "10TH anniversary edition",
            l,
            "Movie Title [10th anniversary edition]",
        ),
        (
            "10Th anniversary edition",
            l,
            "Movie Title [10th anniversary edition]",
        ),
        (
            "10th anniversary edition",
            t,
            "Movie Title [10th Anniversary Edition]",
        ),
        (
            "10TH anniversary edition",
            t,
            "Movie Title [10th Anniversary Edition]",
        ),
        (
            "10Th anniversary edition",
            t,
            "Movie Title [10th Anniversary Edition]",
        ),
        (
            "10th anniversary edition",
            u,
            "Movie Title [10TH ANNIVERSARY EDITION]",
        ),
        (
            "10TH anniversary edition",
            u,
            "Movie Title [10TH ANNIVERSARY EDITION]",
        ),
        (
            "10Th anniversary edition",
            u,
            "Movie Title [10TH ANNIVERSARY EDITION]",
        ),
        ("35mm edition", l, "Movie Title [35mm edition]"),
        ("35MM EDITION", l, "Movie Title [35mm edition]"),
        ("35mm edition", t, "Movie Title [35mm Edition]"),
        ("35MM EDITION", t, "Movie Title [35mm Edition]"),
        ("35mm edition", u, "Movie Title [35MM EDITION]"),
        ("35MM EDITION", u, "Movie Title [35MM EDITION]"),
        ("imax edition", l, "Movie Title [imax edition]"),
        ("imax edition", t, "Movie Title [IMAX Edition]"),
        ("Imax edition", u, "Movie Title [IMAX EDITION]"),
        ("imax version", t, "Movie Title [IMAX Version]"),
        ("IMAX-edition", t, "Movie Title [IMAX-Edition]"),
        ("IMAX_edition", t, "Movie Title [IMAX_Edition]"),
        ("IMAX.eDiTioN", t, "Movie Title [IMAX.Edition]"),
        ("IMAX ed.", l, "Movie Title [imax ed.]"),
        ("IMAX ed.", t, "Movie Title [IMAX Ed.]"),
        ("Imax-ed.", t, "Movie Title [IMAX-Ed.]"),
        ("imax.Ed", t, "Movie Title [IMAX.Ed]"),
        ("Imax_ed", t, "Movie Title [IMAX_Ed]"),
        ("THEATRICAL", t, "Movie Title [Theatrical]"),
        ("director's CUt", t, "Movie Title [Director's Cut]"),
    ];
    for (edition, format, want) in cases {
        assert_eq!(name(format, &m, &with(edition)), want, "{edition} {format}");
    }
    // The special strings in every casing of edition and token.
    for word in ["imax", "3d", "hdr", "dv", "sdr"] {
        let upper = word.to_uppercase();
        let mut title: Vec<char> = word.chars().collect();
        title[0] = title[0].to_ascii_uppercase();
        let title: String = title.into_iter().collect();
        for edition in [word.to_string(), upper.clone(), title] {
            assert_eq!(
                name(l, &m, &with(&edition)),
                format!("Movie Title [{word}]"),
                "{edition}"
            );
            assert_eq!(
                name(t, &m, &with(&edition)),
                format!("Movie Title [{upper}]"),
                "{edition}"
            );
            assert_eq!(
                name(u, &m, &with(&edition)),
                format!("Movie Title [{upper}]"),
                "{edition}"
            );
        }
    }
}

#[test]
fn ids_and_tags() {
    let mut m = MovieInfo {
        title: "Movie Title".into(),
        imdb: Some("tt12345".into()),
        tmdb: Some(123456),
        ..MovieInfo::default()
    };
    let cases = [
        ("{Movie Title} ({ImdbId})", "Movie Title (tt12345)"),
        ("{Movie Title} ({TmdbId})", "Movie Title (123456)"),
        (
            "{Movie Title} {imdb-{ImdbId}}",
            "Movie Title {imdb-tt12345}",
        ),
        (
            "{Movie Title} {{imdb-{ImdbId}}}",
            "Movie Title {{imdb-tt12345}}",
        ),
        (
            "{Movie Title} {{tmdb-{TmdbId}}}",
            "Movie Title {{tmdb-123456}}",
        ),
    ];
    for (format, want) in cases {
        assert_eq!(folder(format, &m), want, "{format}");
    }
    m.imdb = None;
    for format in [
        "{Movie Title} {imdb-{ImdbId}}",
        "{Movie Title} {imdbid-{ImdbId}}",
        "{Movie Title} {{imdb-{ImdbId}}}",
        "{Movie Title} {{imdbid-{ImdbId}}}",
    ] {
        assert_eq!(folder(format, &m), "Movie Title", "{format}");
    }
    m.tmdb = None;
    assert_eq!(folder("{TmdbId}", &m), "0");
}

#[test]
fn folders() {
    let mk = |t: &str, y: u16, c: Option<&str>| MovieInfo {
        title: t.into(),
        year: Some(y),
        collection: c.map(String::from),
        ..MovieInfo::default()
    };
    let cases = [
        (
            mk("Arrival", 2016, None),
            "{Movie Title} ({Release Year})",
            "Arrival (2016)",
        ),
        (
            mk("The Big Short", 2015, None),
            "{Movie TitleThe} ({Release Year})",
            "Big Short, The (2015)",
        ),
        (
            mk("The Big Short", 2015, None),
            "{Movie Title} ({Release Year})",
            "The Big Short (2015)",
        ),
        (
            mk("The Y-Women 14", 2005, Some("The Y-Women Collection")),
            "{Movie CollectionThe}/{Movie TitleThe} ({Release Year})",
            "Y-Women Collection, The/Y-Women 14, The (2005)",
        ),
        (
            mk("The First Year", 1980, Some("A Decade's Worth of Changes")),
            "{Movie CleanCollectionThe}/{Movie TitleThe} ({Release Year})",
            "Decades Worth of Changes, A/First Year, The (1980)",
        ),
        (
            mk("Just a Movie", 1999, None),
            "{Movie Title} ({Release Year})",
            "Just a Movie (1999)",
        ),
        (
            mk("Collectionless Slop", 1949, None),
            "{Movie CollectionThe}/{Movie TitleThe} ({Release Year})",
            "Collectionless Slop (1949)",
        ),
        (
            mk("Con Game", 2021, None),
            "{Movie.Title} ({Release Year})",
            "Con_Game (2021)",
        ),
        (
            mk("Com1 Sat", 2021, None),
            "{Movie.Title} ({Release Year})",
            "Com1_Sat (2021)",
        ),
        (
            mk("The Fantastic Life of Mr. Sisko", 2000, None),
            "{Movie Title:16}",
            "The Fantastic...",
        ),
        (
            mk("The Fantastic Life of Mr. Sisko", 2000, None),
            "{Movie TitleThe:17}",
            "Fantastic Life...",
        ),
        (
            mk("The Fantastic Life of Mr. Sisko", 2000, None),
            "{Movie CleanTitle:-13}",
            "...Mr. Sisko",
        ),
        (
            mk("Movie", 2000, None),
            "{Movie Title} {Quality Full}",
            "Movie",
        ),
    ];
    for (m, format, want) in cases {
        assert_eq!(folder(format, &m), want, "{format}");
    }
    for (title, want) in [
        ("Con Game", "Con_Game (2021)"),
        ("Com1 Sat", "Com1_Sat (2021)"),
    ] {
        assert_eq!(
            name(
                "{Movie.Title} ({Release Year})",
                &mk(title, 2021, None),
                &file()
            ),
            want
        );
    }
    let first = [
        ("The Mist", "M/The Mist"),
        ("A", "A/A"),
        ("30 Rock", "3/30 Rock"),
        ("The '80s Greatest", "8/The '80s Greatest"),
        ("좀비버스", "좀/좀비버스"),
        ("¡Mucha Lucha!", "M/¡Mucha Lucha!"),
        (".hack", "H/hack"),
        ("Ütopya", "U/Ütopya"),
        ("Æon Flux", "A/Æon Flux"),
    ];
    for (title, want) in first {
        assert_eq!(
            folder(
                "{Movie TitleFirstCharacter}\\{Movie Title}",
                &mk(title, 2000, None)
            ),
            want,
            "{title}"
        );
    }
    assert_eq!(
        folder(
            "{movie titlefirstcharacter}\\{movie title}",
            &mk("Westworld", 2000, None)
        ),
        "w/westworld"
    );
    assert_eq!(
        Config::default().movie_folder_name(&mk("Arrival", 2016, None)),
        "Arrival (2016)"
    );
}

#[test]
fn release_group_truncation() {
    let m = MovieInfo {
        title: "The Fantastic Life of Mr. Sisko".into(),
        year: Some(2024),
        ..MovieInfo::default()
    };
    let mut f = file();
    f.quality.as_mut().unwrap().title = "Bluray-1080p".into();
    f.release_group = Some("IWishIWasALittleBitTallerIWishIWasABallerIWishIHadAGirlWhoLookedGoodIWouldCallHerIWishIHadARabbitInAHatWithABatAndASixFourImpala".into());
    assert_eq!(
        name(
            "{Movie Title} ({Release Year}) {Quality Full}-{ReleaseGroup:12}",
            &m,
            &f
        ),
        "The Fantastic Life of Mr. Sisko (2024) Bluray-1080p-IWishIWas..."
    );
    assert_eq!(
        name(
            "{Movie Title} ({Release Year}) {Quality Full}-{ReleaseGroup:-17}",
            &m,
            &f
        ),
        "The Fantastic Life of Mr. Sisko (2024) Bluray-1080p-...ASixFourImpala"
    );
}

fn media(subs: &[&str], audio: &[&str]) -> MediaFacts {
    MediaFacts {
        video_codec: Some("h264".into()),
        audio_codec: Some("dts".into()),
        audio_channels: Some(6),
        audio_languages: audio.iter().map(|s| s.to_string()).collect(),
        subtitle_languages: subs.iter().map(|s| s.to_string()).collect(),
        ..MediaFacts::default()
    }
}

fn with_media(format: &str, m: MediaFacts) -> String {
    let f = FileInfo {
        media: Some(m),
        release_group: None,
        ..file()
    };
    name(format, &movie(), &f)
}

#[test]
fn mediainfo() {
    let full = "{Movie.Title}.{MEDIAINFO.FULL}";
    assert_eq!(
        with_media(full, media(&["eng", "spa", "ita"], &["eng", "spa"])),
        "South.Park.H264.DTS[EN+ES].[EN+ES+IT]"
    );
    assert_eq!(
        with_media(full, media(&["eng", "spa", "ita"], &["eng"])),
        "South.Park.H264.DTS.[EN+ES+IT]"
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
        ("khk", "MN"),
        ("mvf", "MN"),
        ("geo", "KA"),
        ("kat", "KA"),
    ];
    for (code, want) in codes {
        assert_eq!(
            with_media(full, media(&[code], &["eng"])),
            format!("South.Park.H264.DTS.[{want}]"),
            "{code}"
        );
    }
    let mut m3d = media(&["eng"], &["eng"]);
    m3d.multi_view = true;
    assert_eq!(
        with_media("{Movie.Title}.{MEDIAINFO.3D}.{MediaInfo.Simple}", m3d),
        "South.Park.3D.h264.DTS"
    );
    assert_eq!(
        with_media("{Movie.Title}.{MEDIAINFO.3D}", media(&[], &[])),
        "South.Park"
    );
    for (audio, want) in [(vec!["eng"], ""), (vec!["eng", "deu"], "[EN+DE]")] {
        assert_eq!(
            with_media("{MediaInfo AudioLanguages}", media(&["eng"], &audio)),
            want
        );
    }
    for (audio, want) in [(vec!["eng"], "[EN]"), (vec!["eng", "deu"], "[EN+DE]")] {
        assert_eq!(
            with_media("{MediaInfo AudioLanguagesAll}", media(&["eng"], &audio)),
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
    for (h, want) in [
        (None, "South.Park"),
        (Some("HLG"), "South.Park.HDR"),
        (Some("HDR10"), "South.Park.HDR"),
    ] {
        let mut m = media(&["eng"], &["eng"]);
        m.hdr_format = h.map(String::from);
        assert_eq!(
            with_media("{Movie.Title}.{MediaInfo VideoDynamicRange}", m),
            want
        );
    }
    // Radarr has no UnknownHdr type.
    let mut m = media(&["eng"], &["eng"]);
    m.hdr_format = Some("Mystery HDR".into());
    assert_eq!(
        with_media(
            "{MediaInfo VideoDynamicRange}|{MediaInfo VideoDynamicRangeType}",
            m
        ),
        "HDR|"
    );
}

/// Spec §7: data moss may not have.
#[test]
fn missing_data_renders_empty() {
    let bare = MovieInfo {
        title: "T".into(),
        ..MovieInfo::default()
    };
    let f = FileInfo::default();
    let cases = [
        "{Quality Full}",
        "{Quality Title}",
        "{Quality Proper}",
        "{Quality Real}",
        "{MediaInfo Full}",
        "{MediaInfo 3D}",
        "{Edition Tags}",
        "{Custom Formats}",
        "{Movie Certification}",
        "{Movie Collection}",
        "{Movie OriginalTitle}",
        "{ImdbId}",
        "{Release Year}",
        "{Release Hash}",
    ];
    for token in cases {
        assert_eq!(
            name(&format!("{{Movie Title}}{token}"), &bare, &f),
            "T",
            "{token}"
        );
    }
    assert_eq!(name("{Movie Title}{TmdbId}", &bare, &f), "T0");
    assert_eq!(name("{Movie Title:DE}", &bare, &f), "T");
}

#[test]
fn defaults() {
    let m = MovieInfo {
        title: "The Movie: Title".into(),
        year: Some(2010),
        ..MovieInfo::default()
    };
    let mut f = file();
    f.quality.as_mut().unwrap().version = 2;
    assert_eq!(
        Config::default().movie_file_name(&m, &f),
        "The Movie - Title (2010) HDTV-720p Proper"
    );
    assert_eq!(
        Config::default().movie_folder_name(&m),
        "The Movie - Title (2010)"
    );
}
