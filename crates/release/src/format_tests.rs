//! Tests of custom formats: the conditions, the match rule, scoring, and the
//! way a profile's scores change an upgrade decision.

use super::*;

fn cond(kind: Kind) -> Condition {
    Condition {
        name: String::new(),
        kind,
        negate: false,
        required: false,
    }
}

fn title(p: &str) -> Kind {
    Kind::Title { pattern: p.into() }
}

fn source(k: &str) -> Kind {
    Kind::Source { value: k.into() }
}

fn format(conditions: Vec<Condition>) -> CustomFormat {
    CustomFormat {
        name: "Test".into(),
        conditions,
        include_in_name: false,
    }
}

/// Whether `name` (with a size and indexer flags) matches the format.
fn hit(f: &CustomFormat, name: &str) -> bool {
    hit_with(f, name, None, &[])
}

fn hit_with(f: &CustomFormat, name: &str, size_bytes: Option<u64>, flags: &[&str]) -> bool {
    let parsed = parse(name);
    let flags: Vec<String> = flags.iter().map(|s| s.to_string()).collect();
    let release = Candidate {
        size_bytes,
        flags: &flags,
        ..Candidate::named(name, &parsed)
    };
    Compiled::new(f).unwrap().matches(&release, None)
}

const MOVIE: &str = "The.Movie.2020.1080p.BluRay.REMUX.AVC.DTS-HD.MA.5.1-GRP";

// --- each condition type -----------------------------------------------------------

#[test]
fn release_type_tells_single_multi_and_pack_apart() {
    let kind = |t| format(vec![cond(Kind::ReleaseType { value: t })]);
    let single = "Show.S02E05.1080p.WEB-DL.x264-GRP";
    let multi = "Show.S02E05E06.1080p.WEB-DL.x264-GRP";
    let pack = "Show.S02.1080p.WEB-DL.x264-GRP";
    let multi_season = "Show.S01-S03.1080p.WEB-DL.x264-GRP";
    assert!(hit(&kind(ReleaseType::SingleEpisode), single));
    assert!(hit(&kind(ReleaseType::MultiEpisode), multi));
    assert!(hit(&kind(ReleaseType::SeasonPack), pack));
    assert!(hit(&kind(ReleaseType::SeasonPack), multi_season));
    assert!(!hit(&kind(ReleaseType::SingleEpisode), multi));
    assert!(!hit(&kind(ReleaseType::SeasonPack), single));
    // A film has no release type.
    for t in [
        ReleaseType::SingleEpisode,
        ReleaseType::MultiEpisode,
        ReleaseType::SeasonPack,
    ] {
        assert!(!hit(&kind(t), MOVIE));
    }
}

// --- the match rule ------------------------------------------------------------------

// --- validation ----------------------------------------------------------------------

#[test]
fn every_format_error_is_reachable() {
    let bad = |f: CustomFormat| f.validate().unwrap_err();
    assert_eq!(
        bad(CustomFormat {
            name: " ".into(),
            conditions: vec![cond(source("dvd"))],
            include_in_name: false,
        }),
        FormatError::EmptyName
    );
    assert_eq!(bad(format(vec![])), FormatError::NoConditions);
    assert_eq!(
        bad(format(vec![cond(source("dvd")); MAX_CONDITIONS + 1])),
        FormatError::TooManyConditions
    );
    assert_eq!(
        bad(format(vec![cond(source("dvd")), cond(title(" "))])),
        FormatError::EmptyValue(1)
    );
    assert_eq!(
        bad(format(vec![cond(Kind::Language { value: "".into() })])),
        FormatError::EmptyValue(0)
    );
    assert!(matches!(
        bad(format(vec![cond(title("(unclosed"))])),
        FormatError::BadPattern(0, _)
    ));
    assert!(matches!(
        bad(format(vec![cond(title(&"a".repeat(MAX_PATTERN + 1)))])),
        FormatError::BadPattern(0, _)
    ));
    assert!(matches!(
        bad(format(vec![cond(title(r"(a{1000}){1000}"))])),
        FormatError::BadPattern(0, _)
    ));
    assert!(matches!(
        bad(format(vec![cond(title(r"(a)\2"))])),
        FormatError::BadPattern(0, _)
    ));
    assert_eq!(
        bad(format(vec![cond(source("vhs"))])),
        FormatError::UnknownKey(0)
    );
    assert_eq!(
        bad(format(vec![cond(Kind::Modifier {
            value: "huge".into()
        })])),
        FormatError::UnknownKey(0)
    );
    for kind in [
        Kind::Resolution { value: 0 },
        Kind::Size {
            min_gb: Some(5.0),
            max_gb: Some(1.0),
        },
        Kind::Size {
            min_gb: Some(-1.0),
            max_gb: None,
        },
        Kind::Size {
            min_gb: Some(f64::NAN),
            max_gb: None,
        },
        Kind::Year {
            min: Some(2020),
            max: Some(2000),
        },
    ] {
        assert_eq!(bad(format(vec![cond(kind)])), FormatError::BadRange(0));
    }
    assert_eq!(
        bad(format(vec![cond(Kind::Size {
            min_gb: None,
            max_gb: None
        })])),
        FormatError::NoBounds(0)
    );
    assert_eq!(
        bad(format(vec![cond(Kind::Year {
            min: None,
            max: None
        })])),
        FormatError::NoBounds(0)
    );
}

#[test]
fn errors_have_unique_codes_text_and_the_condition_index() {
    let errors = [
        FormatError::EmptyName,
        FormatError::NoConditions,
        FormatError::TooManyConditions,
        FormatError::EmptyValue(2),
        FormatError::BadPattern(2, "x".into()),
        FormatError::UnknownKey(2),
        FormatError::BadRange(2),
        FormatError::NoBounds(2),
    ];
    let mut codes: Vec<&str> = errors.iter().map(|e| e.code()).collect();
    codes.sort_unstable();
    codes.dedup();
    assert_eq!(codes.len(), errors.len());
    assert!(errors.iter().all(|e| !e.to_string().is_empty()));
    assert_eq!(errors.iter().filter(|e| e.index() == Some(2)).count(), 5);
    assert_eq!(FormatError::EmptyName.index(), None);
    assert!(FormatError::UnknownKey(2)
        .to_string()
        .contains("Condition 3"));
}

// --- scoring -------------------------------------------------------------------------

fn score(format: &str, points: i32) -> FormatScore {
    FormatScore {
        format: format.into(),
        score: points,
    }
}

fn profile() -> Profile {
    Profile {
        name: "HD".into(),
        items: vec![Item {
            name: None,
            qualities: vec![Quality::Bluray1080p],
            allowed: true,
        }],
        cutoff: 0,
        upgrade_allowed: true,
        formats: FormatScores::default(),
        scores: vec![
            score("good-group", 50),
            score("hdr", 30),
            score("bad", -100),
        ],
        sizes: Vec::new(),
    }
}

#[test]
fn profile_score_rules_are_checked() {
    assert_eq!(profile().validate(), Ok(()));
    let mut p = profile();
    p.scores.push(score("hdr", 1));
    assert_eq!(
        p.validate(),
        Err(ProfileError::DuplicateScore("hdr".into()))
    );
    for edit in [
        (|p: &mut Profile| p.scores[0].score = MAX_SCORE + 1) as fn(&mut Profile),
        |p| p.scores[0].score = -MAX_SCORE - 1,
        |p| p.formats.min = i32::MIN,
        |p| p.formats.cutoff = MAX_SCORE + 1,
        |p| p.formats.min_upgrade = MAX_SCORE + 1,
    ] {
        let mut p = profile();
        edit(&mut p);
        assert_eq!(p.validate(), Err(ProfileError::ScoreTooLarge));
    }
    let mut p = profile();
    p.scores[0].score = MAX_SCORE;
    p.scores[2].score = -MAX_SCORE;
    assert_eq!(p.validate(), Ok(()));
    assert_eq!(ProfileError::ScoreTooLarge.code(), "score_too_large");
    assert_eq!(
        ProfileError::DuplicateScore("x".into()).code(),
        "duplicate_score"
    );
    assert!(!ProfileError::ScoreTooLarge.to_string().is_empty());
    assert!(!ProfileError::DuplicateScore("x".into())
        .to_string()
        .is_empty());
}

// --- scores change the upgrade result -----------------------------------------------
