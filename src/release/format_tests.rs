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

fn negated(kind: Kind) -> Condition {
    Condition {
        negate: true,
        ..cond(kind)
    }
}

fn required(kind: Kind) -> Condition {
    Condition {
        required: true,
        ..cond(kind)
    }
}

fn title(p: &str) -> Kind {
    Kind::Title { pattern: p.into() }
}

fn group(p: &str) -> Kind {
    Kind::Group { pattern: p.into() }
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
    Compiled::new(f).unwrap().matches(&Candidate {
        name,
        parsed: &parsed,
        size_bytes,
        flags: &flags,
    })
}

const MOVIE: &str = "The.Movie.2020.1080p.BluRay.REMUX.AVC.DTS-HD.MA.5.1-GRP";
const GB: u64 = 1_073_741_824;

// --- each condition type -----------------------------------------------------------

#[test]
fn title_group_and_edition_use_case_blind_expressions() {
    assert!(hit(&format(vec![cond(title("remux"))]), MOVIE));
    assert!(hit(&format(vec![cond(title(r"\bDTS-HD\b"))]), MOVIE));
    assert!(!hit(&format(vec![cond(title("^remux"))]), MOVIE));
    assert!(hit(&format(vec![cond(group("^grp$"))]), MOVIE));
    assert!(!hit(&format(vec![cond(group("^gr$"))]), MOVIE));
    let cut = "The.Movie.2020.Directors.Cut.1080p.BluRay.x264-GRP";
    assert!(hit(
        &format(vec![cond(Kind::Edition {
            pattern: "director".into()
        })]),
        cut
    ));
    assert!(!hit(
        &format(vec![cond(Kind::Edition {
            pattern: "director".into()
        })]),
        MOVIE
    ));
}

#[test]
fn a_name_with_no_group_or_edition_matches_neither_test() {
    let name = "The.Movie.2020.1080p.WEB-DL.x264";
    assert!(!hit(&format(vec![cond(group(".*"))]), name));
    assert!(hit(&format(vec![negated(group(".*"))]), name));
    assert!(!hit(
        &format(vec![cond(Kind::Edition {
            pattern: ".*".into()
        })]),
        name
    ));
}

#[test]
fn source_resolution_and_modifier() {
    assert!(hit(&format(vec![cond(source("bluray"))]), MOVIE));
    assert!(!hit(&format(vec![cond(source("web-dl"))]), MOVIE));
    assert!(hit(
        &format(vec![cond(Kind::Resolution { value: 1080 })]),
        MOVIE
    ));
    assert!(!hit(
        &format(vec![cond(Kind::Resolution { value: 2160 })]),
        MOVIE
    ));
    assert!(hit(
        &format(vec![cond(Kind::Modifier {
            value: "remux".into()
        })]),
        MOVIE
    ));
    assert!(!hit(
        &format(vec![cond(Kind::Modifier {
            value: "none".into()
        })]),
        MOVIE
    ));
}

#[test]
fn language_ignores_case_and_needs_the_word_in_the_name() {
    let french = "The.Movie.2020.FRENCH.1080p.WEB-DL.x264-GRP";
    let lang = |v: &str| format(vec![cond(Kind::Language { value: v.into() })]);
    assert!(hit(&lang("French"), french));
    assert!(hit(&lang("french"), french));
    assert!(!hit(&lang("German"), french));
    assert!(!hit(&lang("French"), MOVIE));
}

#[test]
fn size_bounds_are_inclusive_and_an_unknown_size_never_matches() {
    let size = |min, max| {
        format(vec![cond(Kind::Size {
            min_gb: min,
            max_gb: max,
        })])
    };
    let f = size(Some(2.0), Some(4.0));
    assert!(!hit_with(&f, MOVIE, Some(2 * GB - 1), &[]));
    assert!(hit_with(&f, MOVIE, Some(2 * GB), &[]));
    assert!(hit_with(&f, MOVIE, Some(4 * GB), &[]));
    assert!(!hit_with(&f, MOVIE, Some(4 * GB + 1), &[]));
    assert!(!hit_with(&f, MOVIE, None, &[]));
    assert!(hit_with(&size(Some(2.0), None), MOVIE, Some(500 * GB), &[]));
    assert!(hit_with(&size(None, Some(2.0)), MOVIE, Some(1), &[]));
    // Negated, an unknown size matches: the test failed, so its flip holds.
    let not_big = format(vec![negated(Kind::Size {
        min_gb: Some(10.0),
        max_gb: None,
    })]);
    assert!(hit_with(&not_big, MOVIE, None, &[]));
    assert!(!hit_with(&not_big, MOVIE, Some(11 * GB), &[]));
}

#[test]
fn year_needs_a_year_in_the_name() {
    let year = |min, max| format(vec![cond(Kind::Year { min, max })]);
    assert!(hit(&year(Some(2020), Some(2020)), MOVIE));
    assert!(hit(&year(Some(2000), None), MOVIE));
    assert!(!hit(&year(None, Some(2019)), MOVIE));
    assert!(!hit(&year(Some(1990), None), "Some.Show.S01E01.720p.HDTV"));
}

#[test]
fn indexer_flags_ignore_case() {
    let f = format(vec![cond(Kind::IndexerFlag {
        value: "FreeLeech".into(),
    })]);
    assert!(hit_with(&f, MOVIE, None, &["freeleech", "internal"]));
    assert!(!hit_with(&f, MOVIE, None, &["internal"]));
    assert!(!hit_with(&f, MOVIE, None, &[]));
}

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

#[test]
fn the_same_type_is_or() {
    let f = format(vec![cond(source("web-dl")), cond(source("bluray"))]);
    assert!(hit(&f, MOVIE));
    assert!(hit(&f, "The.Movie.2020.1080p.WEB-DL.x264-GRP"));
    assert!(!hit(&f, "The.Movie.2020.1080p.HDTV.x264-GRP"));
}

#[test]
fn different_types_are_and() {
    let f = format(vec![
        cond(source("bluray")),
        cond(Kind::Resolution { value: 2160 }),
    ]);
    assert!(!hit(&f, MOVIE), "right source, wrong resolution");
    assert!(hit(&f, "The.Movie.2020.2160p.BluRay.x265-GRP"));
    assert!(!hit(&f, "The.Movie.2020.2160p.WEB-DL.x265-GRP"));
}

#[test]
fn a_required_condition_must_match_even_when_another_of_its_type_does() {
    let f = format(vec![required(title("remux")), cond(title("dts"))]);
    assert!(hit(&f, MOVIE));
    assert!(
        !hit(&f, "The.Movie.2020.1080p.BluRay.DTS.x264-GRP"),
        "the optional one matched but the required one did not"
    );
    assert!(
        hit(&f, "The.Movie.2020.1080p.BluRay.REMUX-GRP"),
        "the required one matched; the optional one is then not needed"
    );
}

#[test]
fn a_group_of_only_failed_optional_conditions_fails() {
    let f = format(vec![cond(title("nothere")), cond(title("neither"))]);
    assert!(!hit(&f, MOVIE));
}

#[test]
fn a_required_condition_in_one_type_does_not_touch_another_type() {
    let f = format(vec![
        required(source("bluray")),
        cond(group("^other$")),
        cond(group("^grp$")),
    ]);
    assert!(hit(&f, MOVIE));
}

#[test]
fn negate_flips_one_condition_before_the_rule() {
    let f = format(vec![negated(source("web-dl"))]);
    assert!(hit(&f, MOVIE));
    assert!(!hit(&f, "The.Movie.2020.1080p.WEB-DL.x264-GRP"));
    // Required and negated: "must not be a REMUX", beside "must be 1080p".
    let f = format(vec![required(Kind::Modifier {
        value: "remux".into(),
    })]);
    assert!(hit(&f, MOVIE));
    let not_remux = Condition {
        name: String::new(),
        kind: Kind::Modifier {
            value: "remux".into(),
        },
        negate: true,
        required: true,
    };
    let f = format(vec![not_remux, cond(source("bluray"))]);
    assert!(!hit(&f, MOVIE));
    assert!(hit(&f, "The.Movie.2020.1080p.BluRay.x264-GRP"));
}

#[test]
fn regexes_cannot_make_a_format_slow() {
    // The engine has no back-references and no look-around: time is linear.
    let f = format(vec![cond(title("(a+)+$"))]);
    let name = "a".repeat(50_000) + "!";
    assert!(!hit(&f, &name));
}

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
        bad(format(vec![cond(title(r"(a)\1"))])),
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

#[test]
fn a_format_round_trips_through_json_and_rejects_unknown_fields() {
    let f = format(vec![
        required(title("remux")),
        negated(Kind::Size {
            min_gb: Some(1.5),
            max_gb: None,
        }),
        cond(Kind::ReleaseType {
            value: ReleaseType::SeasonPack,
        }),
    ]);
    let json = serde_json::to_value(&f).unwrap();
    assert_eq!(
        json["conditions"][0],
        serde_json::json!({"type": "title", "pattern": "remux", "negate": false, "required": true})
    );
    assert_eq!(
        json["conditions"][1],
        serde_json::json!({"type": "size", "min_gb": 1.5, "negate": true, "required": false})
    );
    assert_eq!(json["conditions"][2]["value"], "season_pack");
    assert_eq!(serde_json::from_value::<CustomFormat>(json).unwrap(), f);
    // `negate` and `required` may be missing.
    let c: Condition = serde_json::from_str(r#"{"type":"resolution","value":720}"#).unwrap();
    assert!(!c.negate && !c.required);
    assert!(serde_json::from_str::<Condition>(r#"{"type":"nope","value":1}"#).is_err());
    assert!(serde_json::from_str::<Condition>(r#"{"type":"resolution","value":1,"x":1}"#).is_err());
}

// --- scoring -------------------------------------------------------------------------

fn score(format: &str, points: i32) -> FormatScore {
    FormatScore {
        format: format.into(),
        score: points,
    }
}

#[test]
fn a_set_lists_the_formats_a_release_matches() {
    let remux = format(vec![cond(Kind::Modifier {
        value: "remux".into(),
    })]);
    let web = format(vec![cond(source("web-dl"))]);
    let broken = format(vec![cond(title("(unclosed"))]);
    let set = FormatSet::new([("remux", &remux), ("web", &web), ("broken", &broken)]);
    let parsed = parse(MOVIE);
    let c = Candidate {
        name: MOVIE,
        parsed: &parsed,
        size_bytes: None,
        flags: &[],
    };
    assert_eq!(set.matching(&c), ["remux"]);
    assert!(FormatSet::default().matching(&c).is_empty());
}

#[test]
fn the_score_is_the_sum_over_matched_formats_and_ignores_the_rest() {
    let scores = [score("a", 10), score("b", -30), score("c", 5)];
    assert_eq!(total_score(&scores, &[]), 0);
    assert_eq!(total_score(&scores, &["a"]), 10);
    assert_eq!(total_score(&scores, &["a", "b"]), -20);
    assert_eq!(total_score(&scores, &["a", "b", "c", "gone"]), -15);
    assert_eq!(total_score(&[], &["a"]), 0);
    // A sum cannot wrap.
    let big = [score("a", i32::MAX), score("b", i32::MAX)];
    assert_eq!(total_score(&big, &["a", "b"]), i32::MAX);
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

#[test]
fn scores_may_be_missing_in_stored_json() {
    let p: Profile = serde_json::from_str(
        r#"{"name":"x","items":[{"qualities":["sdtv"],"allowed":true}],"cutoff":0,"upgrade_allowed":false}"#,
    )
    .unwrap();
    assert!(p.scores.is_empty());
    assert_eq!(p.format_score(&["anything"]), 0);
}

#[test]
fn the_minimum_score_refuses_releases_below_it() {
    let mut p = profile();
    assert!(p.score_allows(0));
    assert!(!p.score_allows(-1));
    p.formats.min = -50;
    assert!(p.score_allows(-50), "the minimum itself passes");
    assert!(!p.score_allows(-51));
    assert!(p.score_allows(100));
}

// --- scores change the upgrade result -----------------------------------------------

fn held_under(p: &Profile, set: &FormatSet, name: &str) -> Held {
    let parsed = parse(name);
    let matched = set.matching(&Candidate {
        name,
        parsed: &parsed,
        size_bytes: None,
        flags: &[],
    });
    Held {
        quality: parsed.quality,
        revision: parsed.revision,
        format_score: p.format_score(&matched),
    }
}

fn formats() -> FormatSet {
    let good = format(vec![cond(group("^good$"))]);
    let hdr = format(vec![cond(title(r"\bHDR10?\b"))]);
    let bad = format(vec![cond(group("^bad$"))]);
    FormatSet::new([("good-group", &good), ("hdr", &hdr), ("bad", &bad)])
}

const FILE: &str = "The.Movie.2020.1080p.BluRay.x264-OTHER";
const BETTER: &str = "The.Movie.2020.1080p.BluRay.HDR10.x264-GOOD";

#[test]
fn a_format_score_turns_a_refusal_into_an_upgrade() {
    let set = formats();
    let mut p = profile();
    // With no scores, the two releases are equal.
    p.scores.clear();
    let (file, new) = (held_under(&p, &set, FILE), held_under(&p, &set, BETTER));
    assert_eq!((file.format_score, new.format_score), (0, 0));
    assert_eq!(
        is_upgrade(&p, &file, &new, Propers::default()),
        Reason::FormatScoreNotHigher
    );
    // With the profile's scores, the new release matches two formats.
    let p = profile();
    let (file, new) = (held_under(&p, &set, FILE), held_under(&p, &set, BETTER));
    assert_eq!((file.format_score, new.format_score), (0, 80));
    let r = is_upgrade(&p, &file, &new, Propers::default());
    assert_eq!(r, Reason::BetterFormatScore);
    assert!(r.accepts());
}

#[test]
fn a_negative_score_makes_the_release_the_worse_one() {
    let set = formats();
    let p = profile();
    let file = held_under(&p, &set, FILE);
    let new = held_under(&p, &set, "The.Movie.2020.1080p.BluRay.x264-BAD");
    assert_eq!(new.format_score, -100);
    assert_eq!(
        is_upgrade(&p, &file, &new, Propers::default()),
        Reason::FormatScoreNotHigher
    );
    // And the other way round: leaving a bad file is an upgrade.
    assert_eq!(
        is_upgrade(&p, &new, &file, Propers::default()),
        Reason::BetterFormatScore
    );
}

#[test]
fn the_three_score_settings_decide_at_the_edges() {
    let set = formats();
    let file_name = "The.Movie.2020.1080p.BluRay.x264-GOOD"; // 50
                                                             // Minimum upgrade: the new release adds 30 (HDR).
    let mut p = profile();
    let (file, new) = (
        held_under(&p, &set, file_name),
        held_under(&p, &set, BETTER),
    );
    assert_eq!((file.format_score, new.format_score), (50, 80));
    p.formats.min_upgrade = 31;
    assert_eq!(
        is_upgrade(&p, &file, &new, Propers::default()),
        Reason::FormatGainTooSmall
    );
    p.formats.min_upgrade = 30;
    assert_eq!(
        is_upgrade(&p, &file, &new, Propers::default()),
        Reason::BetterFormatScore
    );
    // Cutoff: a file at the cutoff is not upgraded; one point below is.
    p.formats.cutoff = 50;
    assert_eq!(
        is_upgrade(&p, &file, &new, Propers::default()),
        Reason::FormatCutoffMet
    );
    p.formats.cutoff = 51;
    assert_eq!(
        is_upgrade(&p, &file, &new, Propers::default()),
        Reason::BetterFormatScore
    );
    // Minimum: a release below it is refused before any upgrade question.
    p.formats.min = 51;
    assert!(!p.score_allows(file.format_score));
    assert!(p.score_allows(new.format_score));
    assert!(p.cutoff_met(Quality::Bluray1080p, 51));
    assert!(!p.cutoff_met(Quality::Bluray1080p, 50));
}

#[test]
fn a_condition_name_is_kept_and_changes_no_match() {
    let named = Condition {
        name: "Dolby Vision".into(),
        ..cond(title("dv"))
    };
    let json = serde_json::to_value(&named).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"name": "Dolby Vision", "type": "title", "pattern": "dv", "negate": false, "required": false})
    );
    assert_eq!(serde_json::from_value::<Condition>(json).unwrap(), named);
    // No name is not written, and a condition from before names reads as nameless.
    assert!(serde_json::to_value(cond(title("dv")))
        .unwrap()
        .get("name")
        .is_none());
    let old: Condition = serde_json::from_str(r#"{"type":"title","pattern":"dv"}"#).unwrap();
    assert_eq!(old.name, "");
    // The name does not change what matches.
    assert_eq!(
        hit(&format(vec![named]), "The.Movie.2020.DV.2160p-GRP"),
        hit(
            &format(vec![cond(title("dv"))]),
            "The.Movie.2020.DV.2160p-GRP"
        )
    );
}

#[test]
fn a_condition_name_has_a_length_limit() {
    let long = |n: usize| Condition {
        name: "x".repeat(n),
        ..cond(title("dv"))
    };
    assert!(format(vec![long(MAX_CONDITION_NAME)]).validate().is_ok());
    let err = format(vec![cond(title("a")), long(MAX_CONDITION_NAME + 1)])
        .validate()
        .unwrap_err();
    assert_eq!(err, FormatError::NameTooLong(1));
    assert_eq!(err.code(), "name_too_long");
    assert_eq!(err.index(), Some(1));
}
