//! Save-time validation (FileNameValidation and the sample check).

use super::*;

fn messages(cfg: &Config) -> Vec<(&'static str, String)> {
    cfg.validate()
        .into_iter()
        .map(|v| (v.field, v.message))
        .collect()
}

fn one(cfg: Config) -> Vec<(&'static str, String)> {
    messages(&cfg)
}

#[test]
fn defaults_are_valid() {
    assert_eq!(messages(&Config::default()), vec![]);
}

#[test]
fn episode_format_rules() {
    let std_ok = [
        "{Series Title} - S{season:00}E{episode:00}",
        "{season}x{episode}",
        "Season {season} Episode {episode}",
        "{Original Title}",
        "{Original.Filename}",
    ];
    for f in std_ok {
        let msgs = one(Config {
            standard_episode: f.into(),
            ..Config::default()
        });
        assert!(
            msgs.iter().all(
                |(field, m)| *field != "standard_episode" || m == "Produces invalid file names"
            ),
            "{f}: {msgs:?}"
        );
    }
    let bad = one(Config {
        standard_episode: "{Series Title} - {Episode Title}".into(),
        ..Config::default()
    });
    assert_eq!(
        bad,
        vec![(
            "standard_episode",
            "Must contain season and episode numbers OR Original Title".to_string()
        )]
    );
    let bad = one(Config {
        daily_episode: "{Series Title}".into(),
        ..Config::default()
    });
    assert_eq!(
        bad,
        vec![(
            "daily_episode",
            "Must contain Air Date OR Season and Episode OR Original Title".to_string()
        )]
    );
    let ok = one(Config {
        daily_episode: "{Series Title} {Air.Date}".into(),
        ..Config::default()
    });
    assert!(ok.iter().all(|(_, m)| !m.starts_with("Must")));
    let bad = one(Config {
        anime_episode: "{Series Title}".into(),
        ..Config::default()
    });
    assert_eq!(
        bad,
        vec![(
            "anime_episode",
            "Must contain Absolute Episode number OR Season and Episode OR Original Title"
                .to_string()
        )]
    );
    let ok = one(Config {
        anime_episode: "{Series Title} - {absolute:000}".into(),
        ..Config::default()
    });
    assert_eq!(ok, vec![]);
}

#[test]
fn empty_and_illegal() {
    let msgs = one(Config {
        standard_episode: String::new(),
        ..Config::default()
    });
    assert_eq!(
        msgs,
        vec![
            (
                "standard_episode",
                "'Standard Episode Format' must not be empty.".to_string()
            ),
            (
                "standard_episode",
                "Must contain season and episode numbers OR Original Title".to_string()
            ),
        ]
    );
    let msgs = one(Config {
        series_folder: "{Series Title}\0".into(),
        ..Config::default()
    });
    assert_eq!(
        msgs,
        vec![(
            "series_folder",
            "Contains illegal characters: \0".to_string()
        )]
    );
    let msgs = one(Config {
        specials_folder: String::new(),
        ..Config::default()
    });
    assert_eq!(
        msgs,
        vec![(
            "specials_folder",
            "'Specials Folder Format' must not be empty.".to_string()
        )]
    );
}

#[test]
fn folder_rules() {
    let cases = [
        (
            "series_folder",
            "{Series Year}",
            "Must contain series title",
        ),
        ("season_folder", "Season", "Must contain season number"),
        (
            "season_folder",
            "Season {season:2x}",
            "Must contain season number",
        ),
    ];
    for (field, value, want) in cases {
        let mut cfg = Config::default();
        match field {
            "series_folder" => cfg.series_folder = value.into(),
            _ => cfg.season_folder = value.into(),
        }
        assert!(
            messages(&cfg).contains(&(field, want.to_string())),
            "{value}"
        );
    }
    for ok in [
        "{Series CleanTitleTheWithoutYear}",
        "{Series.Title:30}",
        "{Series TitleYear}",
    ] {
        let cfg = Config {
            series_folder: ok.into(),
            ..Config::default()
        };
        assert_eq!(messages(&cfg), vec![], "{ok}");
    }
    let specials = [
        ("Extras", Some("Extras")),
        ("Featurettes", Some("Featurettes")),
        (".hidden", Some(".hidden")),
        ("@eaDir", Some("@eaDir")),
        ("Theme Music", Some("Theme Music")),
        ("Specials", None),
        ("Season 00", None),
    ];
    for (value, hit) in specials {
        let cfg = Config {
            specials_folder: value.into(),
            ..Config::default()
        };
        let msgs = messages(&cfg);
        match hit {
            Some(h) => assert_eq!(
                msgs,
                vec![(
                    "specials_folder",
                    format!("Matches excluded subfolder pattern: {h}")
                )]
            ),
            None => assert_eq!(msgs, vec![], "{value}"),
        }
    }
}

#[test]
fn custom_colon() {
    let cfg = Config {
        colon: ColonFormat::Custom(" : /".into()),
        ..Config::default()
    };
    assert_eq!(
        messages(&cfg),
        vec![("colon", "Contains illegal characters: /:".to_string())]
    );
    let cfg = Config {
        colon: ColonFormat::Custom("꞉".into()),
        ..Config::default()
    };
    assert_eq!(messages(&cfg), vec![]);
}

#[test]
fn movie_rules() {
    let bad = |f: &str| {
        one(Config {
            movie_file: f.into(),
            ..Config::default()
        })
    };
    let msg =
        "Must contain either movie title and release year OR Original Title/Filename".to_string();
    assert_eq!(bad("{Movie Title}"), vec![("movie_file", msg.clone())]);
    assert_eq!(bad("{Release Year}"), vec![("movie_file", msg)]);
    assert_eq!(bad("{Movie CleanTitle} {(Release Year)}"), vec![]);
    assert_eq!(bad("{Original Title}"), vec![]);
    assert_eq!(bad("{Movie OriginalTitle} - {Release.Year}"), vec![]);
    let folder = |f: &str| {
        one(Config {
            movie_folder: f.into(),
            ..Config::default()
        })
    };
    assert_eq!(
        folder("{Release Year}"),
        vec![("movie_folder", "Must contain movie title".to_string())]
    );
    assert_eq!(
        folder("{Movie Title} {Quality Full} {[MediaInfo VideoCodec]}"),
        vec![
            (
                "movie_folder",
                "Must not contain deprecated tokens derived from file properties: {Quality Full}, {[MediaInfo VideoCodec]}".to_string()
            ),
            ("movie_folder", "Unknown token {Quality Full}".to_string()),
            ("movie_folder", "Unknown token {[MediaInfo VideoCodec]}".to_string()),
        ]
    );
    assert_eq!(
        folder("{Movie CollectionThe}/{Movie TitleThe} ({Release Year})"),
        vec![]
    );
    assert_eq!(folder("{Movie Title} {imdb-{ImdbId}}"), vec![]);
}

/// The extra rule beyond the apps: unknown tokens are refused.
#[test]
fn unknown_tokens() {
    let cfg = Config {
        standard_episode:
            "{Series Title} - S{season:00}E{episode:00} {Episode Titel} {Movie Title}".into(),
        series_folder: "{Series Title} {Season}".into(),
        season_folder: "Season {season} {Season Title} {Episode Title}".into(),
        movie_file: "{Movie Title} ({Release Year}) {Series Title} {Release Hash} {Edition Tags}"
            .into(),
        ..Config::default()
    };
    assert_eq!(
        messages(&cfg),
        vec![
            (
                "standard_episode",
                "Unknown token {Episode Titel}".to_string()
            ),
            (
                "standard_episode",
                "Unknown token {Movie Title}".to_string()
            ),
            ("series_folder", "Unknown token {Season}".to_string()),
            ("season_folder", "Unknown token {Episode Title}".to_string()),
            ("movie_file", "Unknown token {Series Title}".to_string()),
        ]
    );
}

#[test]
fn sample_check() {
    // A format that names the episode but parses back to the wrong numbers.
    let cfg = Config {
        standard_episode: "{Series Title} {season}x{episode} - {Episode Title} - S99E99".into(),
        ..Config::default()
    };
    let msgs = messages(&cfg);
    assert_eq!(
        msgs,
        vec![(
            "standard_episode",
            "Produces invalid file names".to_string()
        )]
    );
    // Formats in sub-folders still parse back.
    let cfg = Config {
        standard_episode:
            "{Series Title}\\Season {season}\\S{season:00}E{episode:00} - {Episode Title}".into(),
        anime_episode: "{Series Title} - {absolute:000} - {Episode Title}".into(),
        daily_episode: "{Series Title} - {Air-Date} - {Episode Title}".into(),
        ..Config::default()
    };
    assert_eq!(messages(&cfg), vec![]);
    for style in 0..=5u8 {
        let cfg = Config {
            multi_episode: MultiEpisodeStyle::try_from(style).unwrap(),
            ..Config::default()
        };
        assert_eq!(messages(&cfg), vec![], "style {style}");
    }
}
