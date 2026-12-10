//! Sonarr series-token, folder, truncation and MediaInfo cases (TitleThe*,
//! CleanTitle*, TitleYear*, SeriesYear, SeriesTitleFirstCharacter, Id,
//! ColonReplacement, ReplaceCharacter, ReservedDeviceName,
//! TruncatedSeriesTitle, TruncatedEpisodeTitles, TruncatedReleaseGroup,
//! GetSeriesFolder, GetSeasonFolder, BuildFilePath and the MediaInfo cases
//! of FileNameBuilderFixture).

use super::episode_tests::{build, ep, file, south_park, std_cfg};
use super::*;

fn titled(format: &str, title: &str, year: u16) -> String {
    let s = SeriesInfo {
        title: title.into(),
        year: Some(year),
        ..south_park()
    };
    build(
        &std_cfg(format),
        &s,
        &[ep(15, 6, Some(100), "City Sushi")],
        &file(),
    )
}

#[test]
fn clean_title_table() {
    let cases = [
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
        ("The Title's", "The Title's"),
        ("I'm after I'm", "Im after I'm"),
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
    for (title, want) in cases {
        assert_eq!(titled("{Series CleanTitle}", title, 0), want, "{title}");
    }
}

#[test]
fn title_the_tables() {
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
    ];
    for (title, plain, clean) in the {
        assert_eq!(titled("{Series TitleThe}", title, 0), plain, "{title}");
        assert_eq!(titled("{Series CleanTitleThe}", title, 0), clean, "{title}");
    }
    for title in ["A", "Anne", "Theodore", "3%"] {
        assert_eq!(titled("{Series TitleThe}", title, 0), title);
        assert_eq!(titled("{Series CleanTitleThe}", title, 0), title);
    }
}

#[test]
fn year_variant_tables() {
    let cases: [(&str, &str, u16, &str); 30] = [
        (
            "{Series CleanTitleTheWithoutYear}",
            "The Mist",
            2018,
            "Mist, The",
        ),
        (
            "{Series CleanTitleTheWithoutYear}",
            "The Rat Pack (A&E)",
            1999,
            "Rat Pack, The AandE",
        ),
        (
            "{Series CleanTitleTheWithoutYear}",
            "The Climax: I (Almost) Got Away With It (2016)",
            2016,
            "Climax I Almost Got Away With It, The",
        ),
        ("{Series CleanTitleTheWithoutYear}", "A", 2017, "A"),
        (
            "{Series CleanTitleTheWithoutYear}",
            "The Alienist",
            0,
            "Alienist, The",
        ),
        (
            "{Series CleanTitleTheYear}",
            "The Mist",
            2018,
            "Mist, The 2018",
        ),
        (
            "{Series CleanTitleTheYear}",
            "The Rat Pack (A&E)",
            1999,
            "Rat Pack, The AandE 1999",
        ),
        (
            "{Series CleanTitleTheYear}",
            "The Climax: I (Almost) Got Away With It (2016)",
            2016,
            "Climax I Almost Got Away With It, The 2016",
        ),
        (
            "{Series CleanTitleTheYear}",
            "The Climax: I (Almost) Got Away With It (2016)",
            0,
            "Climax I Almost Got Away With It, The 2016",
        ),
        (
            "{Series CleanTitleTheYear}",
            "The Climax: I (Almost) Got Away With It",
            0,
            "Climax I Almost Got Away With It, The",
        ),
        ("{Series CleanTitleTheYear}", "A", 2017, "A 2017"),
        ("{Series TitleTheYear}", "The Alienist", 0, "Alienist, The"),
        (
            "{Series CleanTitleWithoutYear}",
            "The Mist",
            2018,
            "The Mist",
        ),
        (
            "{Series CleanTitleWithoutYear}",
            "The Rat Pack (A&E)",
            1999,
            "The Rat Pack AandE",
        ),
        (
            "{Series CleanTitleWithoutYear}",
            "The Climax: I (Almost) Got Away With It (2016)",
            2016,
            "The Climax I Almost Got Away With It",
        ),
        (
            "{Series CleanTitleWithoutYear}",
            "The Series Title's (2016)",
            2016,
            "The Series Titles",
        ),
        (
            "{Series CleanTitleWithoutYear}",
            "The Series Title's",
            2016,
            "The Series Title's",
        ),
        (
            "{Series CleanTitleWithoutYear}",
            "The Alienist",
            0,
            "The Alienist",
        ),
        ("{Series CleanTitleYear}", "The Mist", 2018, "The Mist 2018"),
        (
            "{Series CleanTitleYear}",
            "The Rat Pack (A&E)",
            1999,
            "The Rat Pack AandE 1999",
        ),
        (
            "{Series CleanTitleYear}",
            "The Climax: I (Almost) Got Away With It (2016)",
            2016,
            "The Climax I Almost Got Away With It 2016",
        ),
        (
            "{Series CleanTitleYear}",
            "The Series Title's",
            2016,
            "The Series Titles 2016",
        ),
        ("{Series CleanTitleYear}", "The Alienist", 0, "The Alienist"),
        (
            "{Series TitleTheWithoutYear}",
            "The Mist",
            2018,
            "Mist, The",
        ),
        (
            "{Series TitleTheWithoutYear}",
            "The Rat Pack (A&E)",
            1999,
            "Rat Pack, The (A&E)",
        ),
        (
            "{Series TitleTheWithoutYear}",
            "The Climax: I (Almost) Got Away With It (2016)",
            2016,
            "Climax - I (Almost) Got Away With It, The",
        ),
        ("{Series TitleTheWithoutYear}", "A", 2017, "A"),
        (
            "{Series TitleTheYear}",
            "The Mist",
            2018,
            "Mist, The (2018)",
        ),
        (
            "{Series TitleTheYear}",
            "The Rat Pack (A&E)",
            1999,
            "Rat Pack, The (A&E) (1999)",
        ),
        ("{Series TitleTheYear}", "A", 2017, "A (2017)"),
    ];
    for (format, title, year, want) in cases {
        assert_eq!(titled(format, title, year), want, "{format} {title}");
    }
    let more: [(&str, &str, u16, &str); 8] = [
        (
            "{Series TitleTheYear}",
            "The Climax: I (Almost) Got Away With It (2016)",
            2016,
            "Climax - I (Almost) Got Away With It, The (2016)",
        ),
        ("{Series TitleWithoutYear}", "The Mist", 2018, "The Mist"),
        (
            "{Series TitleWithoutYear}",
            "The Rat Pack (A&E)",
            1999,
            "The Rat Pack (A&E)",
        ),
        (
            "{Series TitleWithoutYear}",
            "The Climax: I (Almost) Got Away With It (2016)",
            2016,
            "The Climax - I (Almost) Got Away With It",
        ),
        (
            "{Series TitleWithoutYear}",
            "The Alienist",
            0,
            "The Alienist",
        ),
        ("{Series TitleYear}", "The Mist", 2018, "The Mist (2018)"),
        (
            "{Series TitleYear}",
            "The Rat Pack (A&E)",
            1999,
            "The Rat Pack (A&E) (1999)",
        ),
        (
            "{Series TitleYear}",
            "The Climax: I (Almost) Got Away With It (2016)",
            2016,
            "The Climax - I (Almost) Got Away With It (2016)",
        ),
    ];
    for (format, title, year, want) in more {
        assert_eq!(titled(format, title, year), want, "{format} {title}");
    }
    assert_eq!(
        titled("{Series TitleYear}", "The Alienist", 0),
        "The Alienist"
    );
    assert_eq!(
        titled("{Series TitleTheWithoutYear}", "The Alienist", 0),
        "Alienist, The"
    );
}

fn folder(format: &str, title: &str, year: Option<u16>) -> String {
    let cfg = Config {
        series_folder: format.into(),
        ..Config::default()
    };
    let s = SeriesInfo {
        title: title.into(),
        year,
        ..SeriesInfo::default()
    };
    cfg.series_folder_name(&s)
}

#[test]
fn series_folders() {
    let cases = [
        (
            "{Series Year}\\{Series Title}",
            "The Mist",
            Some(2017),
            "2017\\The Mist",
        ),
        ("{Series Year}\\{Series Title}", "A", Some(2021), "2021\\A"),
        (
            "{Series Year}\\{Series Title}",
            "30 Rock",
            Some(2006),
            "2006\\30 Rock",
        ),
        ("{Series Year}", "No Year", None, "0"),
        ("{Series Title}", "30 Rock", None, "30 Rock"),
        ("{Series.Title}", "30 Rock", None, "30.Rock"),
        (
            "{Series Title}",
            "24/7 Road to the NHL Winter Classic",
            None,
            "24+7 Road to the NHL Winter Classic",
        ),
        ("{Series.Title}", "Venture Bros.", None, "Venture.Bros"),
        ("{Series.Title}", ".hack", None, "hack"),
        (".{Series.Title}.", "30 Rock", None, "30.Rock"),
        ("{Series.Title}", "Con Game", None, "Con_Game"),
        ("{Series.Title}", "Com1 Sat", None, "Com1_Sat"),
        (
            "{Series Title:16}",
            "The Fantastic Life of Mr. Sisko",
            None,
            "The Fantastic...",
        ),
        (
            "{Series TitleThe:17}",
            "The Fantastic Life of Mr. Sisko",
            None,
            "Fantastic Life...",
        ),
        (
            "{Series CleanTitle:-13}",
            "The Fantastic Life of Mr. Sisko",
            None,
            "...Mr. Sisko",
        ),
        (
            "{Series Title:abc}",
            "The Fantastic Life of Mr. Sisko",
            None,
            "The Fantastic Life of Mr. Sisko",
        ),
    ];
    for (format, title, year, want) in cases {
        assert_eq!(folder(format, title, year), want, "{format} {title}");
    }
}

#[test]
fn title_first_character_folders() {
    let cases = [
        ("The Mist", "M\\The Mist"),
        ("A", "A\\A"),
        ("30 Rock", "3\\30 Rock"),
        ("The '80s Greatest", "8\\The '80s Greatest"),
        ("좀비버스", "좀\\좀비버스"),
        ("¡Mucha Lucha!", "M\\¡Mucha Lucha!"),
        (".hack", "H\\hack"),
        ("Ütopya", "U\\Ütopya"),
        ("Æon Flux", "A\\Æon Flux"),
    ];
    for (title, want) in cases {
        assert_eq!(
            folder("{Series TitleFirstCharacter}\\{Series Title}", title, None),
            want,
            "{title}"
        );
    }
    assert_eq!(
        folder(
            "{series titlefirstcharacter}\\{series title}",
            "Westworld",
            None
        ),
        "w\\westworld"
    );
}

#[test]
fn id_tokens() {
    let cfg = |f: &str| Config {
        series_folder: f.into(),
        ..Config::default()
    };
    let s = SeriesInfo {
        title: "Series Title".into(),
        imdb: Some("tt12345".into()),
        tvdb: Some(12345),
        tvmaze: Some(54321),
        tmdb: Some(11223),
        ..SeriesInfo::default()
    };
    let cases = [
        ("{Series Title} ({ImdbId})", "Series Title (tt12345)"),
        ("{Series Title} ({TvdbId})", "Series Title (12345)"),
        ("{Series Title} ({TvMazeId})", "Series Title (54321)"),
        ("{Series Title} ({TmdbId})", "Series Title (11223)"),
    ];
    for (format, want) in cases {
        assert_eq!(cfg(format).series_folder_name(&s), want);
    }
    // Spec §7: missing ids.
    let bare = SeriesInfo {
        title: "Series Title".into(),
        ..SeriesInfo::default()
    };
    let empty = [
        ("{ImdbId}", ""),
        ("{TvdbId}", "0"),
        ("{TvMazeId}", ""),
        ("{TmdbId}", ""),
        ("{Series Title}{ [ImdbId]}", "Series Title"),
    ];
    for (format, want) in empty {
        assert_eq!(cfg(format).series_folder_name(&bare), want, "{format}");
    }
}
