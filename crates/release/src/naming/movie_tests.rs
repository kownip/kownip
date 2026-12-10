//! Radarr cases ported from `NzbDrone.Core.Test/OrganizerTests` (FileNameBuilderFixture,
//! EditionTagsFixture, IdFixture, OriginalTitleFixture, CustomFormatsFixture,
//! CleanTitle*, TitleThe, CollectionThe, CleanCollectionThe, ColonReplacement,
//! MovieTitleFirstCharacter, ReservedDeviceName, TruncatedMovieTitle,
//! TruncatedReleaseGroup, GetMovieFolderFixture).

use super::*;

pub(super) fn movie() -> MovieInfo {
    MovieInfo {
        title: "South Park".into(),
        original_title: Some("South of the Park".into()),
        translations: vec![
            ("de".into(), "German South Park".into()),
            ("fr".into(), "French South Park".into()),
        ],
        tmdb: Some(1),
        ..MovieInfo::default()
    }
}

pub(super) fn file() -> FileInfo {
    FileInfo {
        quality: Some(QualityName {
            title: "HDTV-720p".into(),
            version: 1,
            real: 0,
            anime: false,
        }),
        release_group: Some("RadarrTest".into()),
        ..FileInfo::default()
    }
}

pub(super) fn cfg(format: &str) -> Config {
    Config {
        movie_file: format.into(),
        ..Config::default()
    }
}

pub(super) fn name(format: &str, m: &MovieInfo, f: &FileInfo) -> String {
    cfg(format).movie_file_name(m, f)
}

pub(super) fn folder(format: &str, m: &MovieInfo) -> String {
    Config {
        movie_folder: format.into(),
        ..Config::default()
    }
    .movie_folder_name(m)
}

#[test]
fn simple_patterns() {
    let mut proper = file();
    proper.quality.as_mut().unwrap().version = 2;
    let mut real = file();
    real.quality.as_mut().unwrap().real = 1;
    let cases = [
        ("{Movie Title}", file(), "South Park"),
        ("{Movie_Title}", file(), "South_Park"),
        ("{Movie.Title}", file(), "South.Park"),
        ("{Movie-Title}", file(), "South-Park"),
        ("{MOVIE TITLE}", file(), "SOUTH PARK"),
        ("{mOvIe-tItLE}", file(), "South-Park"),
        ("{movie title}", file(), "south park"),
        ("{Movie Title:FR}", file(), "French South Park"),
        ("{Movie Title:JP}", file(), "South Park"),
        ("{Movie Title:JA}", file(), "South Park"),
        ("{Movie Title:JP|FR}", file(), "French South Park"),
        ("{Movie Title:JP|CN}", file(), "South Park"),
        ("{Movie Title:ger}", file(), "German South Park"),
        ("{Movie CleanTitle:DE}", file(), "German South Park"),
        ("{Movie OriginalTitle}", file(), "South of the Park"),
        ("{Movie CleanOriginalTitle}", file(), "South of the Park"),
        ("{Movie Collection}", file(), ""),
        ("{Quality Title}", file(), "HDTV-720p"),
        ("{Quality Proper}", proper.clone(), "Proper"),
        ("{Quality Real}", real.clone(), "REAL"),
        (
            "{Movie Title} [{Quality Title}]",
            file(),
            "South Park [HDTV-720p]",
        ),
        ("{Release Group}", file(), "RadarrTest"),
        (
            "{Movie.Title}.{_Quality.Title_}",
            file(),
            "South.Park._HDTV-720p",
        ),
        ("{Quality Title} {Quality Proper}", file(), "HDTV-720p"),
        (
            "{Movie Title} [{Quality Title}] {[Quality Proper]}",
            proper.clone(),
            "South Park [HDTV-720p] [Proper]",
        ),
        (
            "{Movie Title} [{Quality Title}] {[Quality Proper]}",
            file(),
            "South Park [HDTV-720p]",
        ),
        (
            "{Movie Title} [{Quality Full}]",
            file(),
            "South Park [HDTV-720p]",
        ),
        (
            "{Movie Title} [{Quality Full}]",
            proper,
            "South Park [HDTV-720p Proper]",
        ),
        (
            "{Movie Title} [{Quality Full}]",
            real,
            "South Park [HDTV-720p REAL]",
        ),
        ("{Movie Title}{-Release Hash}", file(), "South Park"),
        (
            "{Movie Title}\\\\{Quality Title}",
            file(),
            "South Park/HDTV-720p",
        ),
        ("{Movie Collection}/{Movie Title}", file(), "South Park"),
        ("{Nope}", file(), ""),
    ];
    for (format, f, want) in cases {
        assert_eq!(name(format, &movie(), &f), want, "{format}");
    }
}

#[test]
fn certification_collection_and_year() {
    let mut m = movie();
    m.certification = Some("R".into());
    m.collection = Some("South Part Collection".into());
    m.year = Some(2020);
    m.tmdb = Some(124578);
    let cases = [
        ("{Movie Certification}", "R"),
        ("{Movie Collection}", "South Part Collection"),
        ("{Movie Title} ({Release Year})", "South Park (2020)"),
        ("{Movie TitleFirstCharacter}", "S"),
        ("{Movie TitleFirstCharacter:FR}", "F"),
    ];
    for (format, want) in cases {
        assert_eq!(name(format, &m, &file()), want, "{format}");
    }
    let mut f = file();
    f.media = Some(MediaFacts {
        video_codec: Some("h264".into()),
        audio_codec: Some("dts".into()),
        audio_channels: Some(6),
        audio_languages: vec!["eng".into()],
        ..MediaFacts::default()
    });
    let got = name("{Movie CleanTitle} ({Release Year}) [{Quality Title}] [tmdb-{TmdbId}] [{MediaInfo AudioCodec}]", &m, &f);
    assert_eq!(got, "South Park (2020) [HDTV-720p] [tmdb-124578] [DTS]");
    m.year = None;
    assert_eq!(
        name("{Movie Title} ({Release Year})", &m, &file()),
        "South Park ()"
    );
    m.year = Some(0);
    assert_eq!(
        name("{Movie Title}{ (Release Year)}", &m, &file()),
        "South Park"
    );
}

#[test]
fn clean_and_the_tables() {
    let clean = [
        ("Florence + the Machine", "Florence + the Machine"),
        ("Beyoncé X10", "Beyonce X10"),
        (
            "Girlfriends' Guide to Divorce",
            "Girlfriends Guide to Divorce",
        ),
        (
            "Rule #23: Never Lie to the Kids",
            "Rule #23 Never Lie to the Kids",
        ),
        (
            "Anne Hathaway/Florence + The Machine",
            "Anne Hathaway Florence + The Machine",
        ),
        ("Chris Rock/Prince", "Chris Rock Prince"),
        ("Karma's a B*tch!", "Karmas a B-tch!"),
        (
            "Ke$ha: My Crazy Beautiful Life",
            "Ke$ha My Crazy Beautiful Life",
        ),
        ("$#*! My Dad Says", "$#-! My Dad Says"),
        ("Free! - Iwatobi Swim Club", "Free! Iwatobi Swim Club"),
        (
            "Tamara Ecclestone: Billion $$ Girl",
            "Tamara Ecclestone Billion $$ Girl",
        ),
        (
            "Marvel's Agents of S.H.I.E.L.D.",
            "Marvels Agents of S.H.I.E.L.D",
        ),
        ("Castle (2009)", "Castle 2009"),
        ("Law & Order (UK)", "Law and Order UK"),
        ("Is this okay?", "Is this okay"),
        ("[a] title", "a title"),
        ("backslash \\ backlash", "backslash backlash"),
        ("I'm the Boss", "Im the Boss"),
        ("I've Been Caught", "Ive Been Caught"),
        ("I'm Lost", "Im Lost"),
        ("That'll Be The Day", "Thatll Be The Day"),
        ("I'd Rather Be Alone", "Id Rather Be Alone"),
        ("I Can't Die", "I Cant Die"),
        ("Won`t Get Fooled Again", "Wont Get Fooled Again"),
        ("Don’t Blink", "Dont Blink"),
        ("The ` Legend of Kings", "The Legend of Kings"),
        ("Joker: Folie à deux", "Joker Folie a deux"),
    ];
    for (title, want) in clean {
        let m = MovieInfo {
            title: title.into(),
            ..MovieInfo::default()
        };
        assert_eq!(name("{Movie CleanTitle}", &m, &file()), want, "{title}");
    }
    let the = [
        ("The Mist", "Mist, The", "Mist, The"),
        (
            "A Place to Call Home",
            "Place to Call Home, A",
            "Place to Call Home, A",
        ),
        (
            "An Adventure in Space and Time",
            "Adventure in Space and Time, An",
            "Adventure in Space and Time, An",
        ),
        ("The Flash (2010)", "Flash, The (2010)", "Flash, The 2010"),
        (
            "A League Of Their Own (AU)",
            "League Of Their Own, A (AU)",
            "League Of Their Own, A AU",
        ),
        (
            "The Fixer (ZH) (2015)",
            "Fixer, The (ZH) (2015)",
            "Fixer, The ZH 2015",
        ),
        (
            "The Sixth Sense 2 (Thai)",
            "Sixth Sense 2, The (Thai)",
            "Sixth Sense 2, The Thai",
        ),
        (
            "The Amazing Race (Latin America)",
            "Amazing Race, The (Latin America)",
            "Amazing Race, The Latin America",
        ),
        (
            "The Rat Pack (A&E)",
            "Rat Pack, The (A&E)",
            "Rat Pack, The AandE",
        ),
        (
            "The Climax: I (Almost) Got Away With It (2016)",
            "Climax - I (Almost) Got Away With It, The (2016)",
            "Climax I Almost Got Away With It, The 2016",
        ),
        ("", "", ""),
    ];
    for (title, plain, clean) in the {
        let m = MovieInfo {
            title: title.into(),
            ..MovieInfo::default()
        };
        assert_eq!(name("{Movie TitleThe}", &m, &file()), plain, "{title}");
        assert_eq!(name("{Movie CleanTitleThe}", &m, &file()), clean, "{title}");
    }
    for title in ["A", "Anne", "Theodore", "3%"] {
        let m = MovieInfo {
            title: title.into(),
            ..MovieInfo::default()
        };
        assert_eq!(name("{Movie TitleThe}", &m, &file()), title);
        assert_eq!(name("{Movie CleanTitleThe}", &m, &file()), title);
    }
}

#[test]
fn collection_tables() {
    let plain = [
        ("The Badger Collection", "Badger Collection, The"),
        ("The Mover Collection", "Mover Collection, The"),
        ("A Stupid Collection", "Stupid Collection, A"),
        ("An Astounding Collection", "Astounding Collection, An"),
        (
            "The Amazing Animal-Hero Collection (2001)",
            "Amazing Animal-Hero Collection, The (2001)",
        ),
        ("A Different Movie (AU)", "Different Movie, A (AU)"),
        ("The Repairer (ZH) (2015)", "Repairer, The (ZH) (2015)"),
        ("The Eighth Sense 2 (Thai)", "Eighth Sense 2, The (Thai)"),
        (
            "The Astonishing Jog (Latin America)",
            "Astonishing Jog, The (Latin America)",
        ),
        ("The Hampster Pack (B&F)", "Hampster Pack, The (B&F)"),
        (
            "The Gasm: I (Almost) Got Away With It (1900)",
            "Gasm - I (Almost) Got Away With It, The (1900)",
        ),
        ("A", "A"),
        ("Anne", "Anne"),
        ("Theodore", "Theodore"),
        ("3%", "3%"),
    ];
    let clean = [
        ("The Badger's Collection", "Badgers Collection, The"),
        ("@ The Movies Collection", "@ The Movies Collection"),
        (
            "A Stupid/Idiotic Collection",
            "Stupid Idiotic Collection, A",
        ),
        (
            "An Astounding & Amazing Collection",
            "Astounding and Amazing Collection, An",
        ),
        (
            "The Amazing Animal-Hero's Collection (2001)",
            "Amazing Animal-Heros Collection, The 2001",
        ),
        ("A Different Movië (AU)", "Different Movie, A AU"),
        ("The Repairër (ZH) (2015)", "Repairer, The ZH 2015"),
        ("The Eighth Sensë 2 (Thai)", "Eighth Sense 2, The Thai"),
        (
            "The Astonishing Jæg (Latin America)",
            "Astonishing Jaeg, The Latin America",
        ),
        ("The Hampster Pack (B&F)", "Hampster Pack, The BandF"),
        (
            "The Gásm: I (Almost) Got Away With It (1900)",
            "Gasm I Almost Got Away With It, The 1900",
        ),
        ("A", "A"),
        ("Anne", "Anne"),
        ("Theodore", "Theodore"),
        ("3%", "3%"),
    ];
    let with = |c: &str| MovieInfo {
        title: "Movie Title".into(),
        collection: Some(c.into()),
        ..MovieInfo::default()
    };
    for (c, want) in plain {
        assert_eq!(
            name("{Movie CollectionThe}", &with(c), &file()),
            want,
            "{c}"
        );
    }
    for (c, want) in clean {
        assert_eq!(
            name("{Movie CleanCollectionThe}", &with(c), &file()),
            want,
            "{c}"
        );
    }
    let none = MovieInfo {
        title: "Movie Title".into(),
        ..MovieInfo::default()
    };
    assert_eq!(name("{Movie CleanCollectionThe}", &none, &file()), "");
    assert_eq!(name("{Movie CollectionThe}", &none, &file()), "");
}

#[test]
fn colon_replacement() {
    let cases = [
        ("CSI: Vegas", ColonFormat::Smart, "CSI - Vegas"),
        ("CSI: Vegas", ColonFormat::Dash, "CSI- Vegas"),
        ("CSI: Vegas", ColonFormat::Delete, "CSI Vegas"),
        ("CSI: Vegas", ColonFormat::SpaceDash, "CSI - Vegas"),
        ("CSI: Vegas", ColonFormat::SpaceDashSpace, "CSI - Vegas"),
        ("Movie:Title", ColonFormat::Smart, "Movie-Title"),
        ("Movie:Title", ColonFormat::Dash, "Movie-Title"),
        ("Movie:Title", ColonFormat::Delete, "MovieTitle"),
        ("Movie:Title", ColonFormat::SpaceDash, "Movie -Title"),
        ("Movie:Title", ColonFormat::SpaceDashSpace, "Movie - Title"),
    ];
    for (title, colon, want) in cases {
        let mut c = cfg("{Movie Title}");
        c.colon = colon.clone();
        let m = MovieInfo {
            title: title.into(),
            ..MovieInfo::default()
        };
        assert_eq!(c.movie_file_name(&m, &file()), want, "{title} {colon:?}");
    }
}

#[test]
fn separators_and_duplicates() {
    for sep in [' ', '-', '.', '_'] {
        let end = format!("{{Quality{sep}Title}}{sep}{{Quality{sep}Proper}}");
        assert_eq!(name(&end, &movie(), &file()), "HDTV-720p");
        let mid =
            format!("{{Quality{sep}Title}}{sep}{{Quality{sep}Proper}}{sep}{{Movie{sep}Title}}");
        assert_eq!(
            name(&mid, &movie(), &file()),
            format!("HDTV-720p{sep}South{sep}Park")
        );
    }
    let m = MovieInfo {
        title: "Venture Bros.".into(),
        ..MovieInfo::default()
    };
    assert_eq!(name("{Movie.Title}", &m, &file()), "Venture.Bros");
}

#[test]
fn release_group_and_original() {
    let mut f = file();
    f.release_group = None;
    assert_eq!(name("{Release Group}", &movie(), &f), "Radarr");
    for format in [
        "{Movie Title}{-Release Group}",
        "{Movie Title}{ Release Group}",
        "{Movie Title}{ [Release Group]}",
    ] {
        assert_eq!(name(format, &movie(), &f), "South Park", "{format}");
    }
    let mut c = cfg("{Release Group}");
    c.movie_default_group = "moss".into();
    assert_eq!(c.movie_file_name(&movie(), &f), "moss");
    for group in ["0SEC", "2HD", "IMMERSE"] {
        f.release_group = Some(group.into());
        assert_eq!(name("{Release Group}", &movie(), &f), group);
    }
    let rock = MovieInfo {
        title: "30 Rock".into(),
        ..MovieInfo::default()
    };
    let mut f = file();
    f.scene_name = Some("30.Rock.S01E01.xvid-LOL".into());
    f.original_filename = Some("30 Rock - S01E01 - Test".into());
    assert_eq!(
        name("{Movie Title} - {Original Title}", &rock, &f),
        "30 Rock - 30.Rock.S01E01.xvid-LOL"
    );
    assert_eq!(
        name("{Original Title}", &rock, &f),
        "30.Rock.S01E01.xvid-LOL"
    );
    assert_eq!(
        name("{Original Filename}", &rock, &f),
        "30 Rock - S01E01 - Test"
    );
    f.scene_name = None;
    f.original_filename = Some("existing.file".into());
    assert_eq!(name("{Original Title}", &rock, &f), "existing.file");
    // OriginalTitleFixture.
    let my = MovieInfo {
        title: "My Movie".into(),
        ..MovieInfo::default()
    };
    let mut f = file();
    f.original_filename = Some("My Movie".into());
    assert_eq!(
        name("{Movie Title} {[Original Title]}", &my, &f),
        "My Movie"
    );
    assert_eq!(name("{Original Title}", &my, &f), "My Movie");
    f.scene_name = Some("my.movie.2008".into());
    assert_eq!(
        name("{Movie Title} {[Original Title]}", &my, &f),
        "My Movie [my.movie.2008]"
    );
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
        assert_eq!(name(format, &movie(), &f), want, "{format}");
    }
    for format in [
        "{Custom Formats}",
        "{Custom Format}",
        "{Custom Format:INTERNAL}",
        "{Custom Format:AMZN}",
    ] {
        assert_eq!(name(format, &movie(), &file()), "", "{format}");
    }
}
