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
