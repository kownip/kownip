// --- parse ---------------------------------------------------------------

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
