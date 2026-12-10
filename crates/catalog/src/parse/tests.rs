// --- parse ---------------------------------------------------------------

#[test]
fn parse_movie() {
    let tests = [
        ("Dune (2021).mkv", "Dune", 2021, ""),
        ("Dune (2021)/Dune (2021).mkv", "Dune", 2021, ""),
        ("Dune (2021)/movie.mkv", "Dune", 2021, ""),
        (
            "Movies/Dune (2021)/Dune (2021) - 4K.mkv",
            "Dune",
            2021,
            "4K",
        ),
        (
            "Blade Runner (1982) {edition-Final Cut}.mkv",
            "Blade Runner",
            1982,
            "Final Cut",
        ),
        ("Dune.2021.1080p.BluRay.x264-GRP.mkv", "Dune", 2021, ""),
        ("The.Matrix.1999.2160p.mkv", "The Matrix", 1999, ""),
        ("Dune.mkv", "Dune", 0, ""),
        ("Some  Movie.mp4", "Some Movie", 0, ""),
        (
            "2001 A Space Odyssey (1968).mkv",
            "2001 A Space Odyssey",
            1968,
            "",
        ),
        (
            "Dune (2021) - Director's Cut.mkv",
            "Dune",
            2021,
            "Director's Cut",
        ),
    ];
    for (rel, title, year, edition) in tests {
        let got = super::parse_movie(rel);
        assert_eq!(
            (got.title.as_str(), got.year, got.edition.as_str()),
            (title, year, edition),
            "{rel}"
        );
    }
    // Go accepts a backslash path too, as Windows would report it.
    let got = super::parse_movie(r"Dune (2021)\Dune (2021).mkv");
    assert_eq!((got.title.as_str(), got.year), ("Dune", 2021));
}

#[test]
fn parse_show() {
    type Case = (&'static str, &'static str, i64, Vec<(i64, i64)>);
    let tests: [Case; 17] = [
        (
            "Show Name (2019)/Season 01/Show Name - S01E02 - The Pilot.mkv",
            "Show Name",
            2019,
            vec![(1, 2)],
        ),
        (
            "Show Name (2019)/Season 01/Show Name - 1x02 - The Pilot.mkv",
            "Show Name",
            2019,
            vec![(1, 2)],
        ),
        (
            "Show.Name.S01E02.1080p.WEB-DL.x264-GRP.mkv",
            "Show Name",
            0,
            vec![(1, 2)],
        ),
        (
            "Show.Name.2020.S01E02.720p.mkv",
            "Show Name",
            2020,
            vec![(1, 2)],
        ),
        (
            "Show.Name.S01E01E02.1080p.mkv",
            "Show Name",
            0,
            vec![(1, 1), (1, 2)],
        ),
        (
            "Show.Name.S01E01-E02.1080p.mkv",
            "Show Name",
            0,
            vec![(1, 1), (1, 2)],
        ),
        (
            "Show.Name.S01E01E02E03.mkv",
            "Show Name",
            0,
            vec![(1, 1), (1, 2), (1, 3)],
        ),
        ("show.name.s01e02.mkv", "show name", 0, vec![(1, 2)]),
        (
            "Show Name/Season 1/Show.Name.1x02.HDTV.mkv",
            "Show Name",
            0,
            vec![(1, 2)],
        ),
        (
            "Show Name (2020)/Season 01/S01E02 - The Pilot.mkv",
            "Show Name",
            2020,
            vec![(1, 2)],
        ),
        (
            "Show Name - S01E02 - The Pilot.mkv",
            "Show Name",
            0,
            vec![(1, 2)],
        ),
        ("Show.Name.S00E05.1080p.mkv", "Show Name", 0, vec![(0, 5)]),
        ("Show.Name.S01E100.mkv", "Show Name", 0, vec![(1, 100)]),
        ("S01E02.mkv", "", 0, vec![(1, 2)]),
        ("Dune (2021).mkv", "Dune", 2021, vec![]),
        ("Show.Name.2020.1080p.mkv", "Show Name", 2020, vec![]),
        // Go's backslash path, as Windows reports it.
        (
            r"Show Name (2020)\Season 01\Show Name - S01E02.mkv",
            "Show Name",
            2020,
            vec![(1, 2)],
        ),
    ];
    for (rel, title, year, episodes) in tests {
        let got = super::parse_show(rel);
        assert_eq!(got.title, title, "{rel}");
        assert_eq!(got.year, year, "{rel}");
        let got_episodes: Vec<(i64, i64)> =
            got.episodes.iter().map(|e| (e.season, e.number)).collect();
        assert_eq!(got_episodes, episodes, "{rel}");
    }
}

#[test]
fn parsed_show_key() {
    let a = super::parse_show("Show.Name.S01E02.mkv");
    let b = super::parse_show("Show Name/Season 02/Show Name - S02E05.mkv");
    assert_eq!(a.key(), b.key(), "same series got different keys");
    let c = super::parse_show("Show.Name.2020.S01E02.mkv");
    assert_ne!(c.key(), a.key(), "different years share a key");
}

#[test]
fn show_folder_is_the_nearest_folder_that_is_not_a_season() {
    use super::show_folder;
    for (rel, want) in [
        (
            "Show (2009)/Season 01/Show - S01E01.mkv",
            Some("Show (2009)"),
        ),
        ("Show (2009)/Show - S01E01.mkv", Some("Show (2009)")),
        ("Anime/Show/Specials/Show - S00E01.mkv", Some("Anime/Show")),
        ("Season 01/Show - S01E01.mkv", None),
        ("Show - S01E01.mkv", None),
    ] {
        assert_eq!(show_folder(rel).as_deref(), want, "{rel}");
    }
}

#[test]
fn parsed_movie_key() {
    let a = super::parse_movie("Dune (2021)/Dune (2021).mkv");
    let b = super::parse_movie("dune (2021) - 4K.mkv");
    assert_eq!(a.key(), b.key(), "same movie got different keys");
    let c = super::parse_movie("Dune (1984).mkv");
    assert_ne!(c.key(), a.key(), "different years share a key");
}

#[test]
fn sort_title() {
    for (input, want) in [
        ("The Matrix", "matrix"),
        ("A Quiet Place", "quiet place"),
        ("An Education", "education"),
        ("Dune", "dune"),
        ("The", "the"),
    ] {
        assert_eq!(super::sort_title(input), want, "{input}");
    }
}

#[test]
fn is_video_file() {
    for (name, want) in [
        ("a.mkv", true),
        ("dir/a.MP4", true),
        ("a.srt", false),
        ("a.nfo", false),
        (".hidden.mkv", false),
        ("dir/._a.mkv", false),
        ("noext", false),
    ] {
        assert_eq!(super::is_video_file(name), want, "{name}");
    }
}
