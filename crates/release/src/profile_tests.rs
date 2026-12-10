//! Tests of the quality list, size limits, profiles and upgrade rules.

use super::*;
use Quality::*;

fn item(q: Quality, allowed: bool) -> Item {
    Item {
        name: None,
        qualities: vec![q],
        allowed,
    }
}

fn group(name: &str, qs: &[Quality], allowed: bool) -> Item {
    Item {
        name: Some(name.to_string()),
        qualities: qs.to_vec(),
        allowed,
    }
}

/// SDTV, 720p, a WEB 1080p group, Bluray 1080p; cutoff is the group.
fn profile() -> Profile {
    Profile {
        name: "HD".into(),
        items: vec![
            item(Sdtv, true),
            item(WebDl720p, true),
            group("WEB 1080p", &[WebDl1080p, WebRip1080p], true),
            item(Bluray1080p, true),
        ],
        cutoff: 2,
        upgrade_allowed: true,
        formats: FormatScores::default(),
        scores: Vec::new(),
        sizes: Vec::new(),
    }
}

fn held(quality: Quality) -> Held {
    Held {
        quality,
        ..Held::default()
    }
}

fn scored(quality: Quality, score: i32) -> Held {
    Held {
        quality,
        format_score: score,
        ..Held::default()
    }
}

fn revised(quality: Quality, version: u8, real: u8) -> Held {
    Held {
        quality,
        revision: Revision {
            version,
            real,
            repack: false,
        },
        ..Held::default()
    }
}

// --- the quality list --------------------------------------------------------

#[test]
fn the_table_is_in_enum_order_with_unique_keys() {
    let all: Vec<Quality> = Quality::all().collect();
    assert_eq!(all.len(), 30);
    for (i, q) in all.iter().enumerate() {
        assert_eq!(*q as usize, i, "{} is out of order", q.key());
    }
    assert!(all.windows(2).all(|w| w[0] < w[1]));
    let mut keys: Vec<&str> = all.iter().map(|q| q.key()).collect();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), 30);
}

#[test]
fn keys_round_trip_and_names_match_the_parser() {
    for q in Quality::all() {
        assert_eq!(Quality::from_key(q.key()), Some(q));
        let json = serde_json::to_string(&q).unwrap();
        assert_eq!(json, format!("\"{}\"", q.key()));
        assert_eq!(serde_json::from_str::<Quality>(&json).unwrap(), q);
    }
    assert_eq!(Quality::from_key("nope"), None);
    assert!(serde_json::from_str::<Quality>("\"nope\"").is_err());
    assert_eq!(WebDl1080p.key(), "webdl-1080p");
    assert_eq!(
        parse("Show.S01E01.1080p.WEB-DL.x264-G").quality.key(),
        "webdl-1080p"
    );
}

#[test]
fn default_limits_are_valid_and_grow_with_resolution() {
    for q in Quality::all() {
        assert_eq!(q.default_limits().validate(), Ok(()), "{}", q.key());
    }
    assert!(WebDl2160p.default_limits().min > WebDl1080p.default_limits().min);
    assert_eq!(Remux1080p.default_limits().max, None);
    assert_eq!(Cam.default_limits().preferred, None);
}

// --- sizes ---------------------------------------------------------------------

const MB: u64 = 1_048_576;

fn limits(min: f64, preferred: Option<f64>, max: Option<f64>) -> SizeLimits {
    SizeLimits {
        min,
        preferred,
        max,
    }
}

#[test]
fn an_unknown_size_passes() {
    let l = limits(10.0, None, Some(20.0));
    assert_eq!(check_size(&l, None, Some(45.0), 1), SizeCheck::Pass);
}

#[test]
fn bounds_are_inclusive_per_minute() {
    let l = limits(10.0, None, Some(20.0));
    // 45 minutes: 450 MB is exactly the minimum, 900 MB the maximum.
    assert_eq!(
        check_size(&l, Some(450 * MB), Some(45.0), 1),
        SizeCheck::Pass
    );
    assert_eq!(
        check_size(&l, Some(900 * MB), Some(45.0), 1),
        SizeCheck::Pass
    );
    assert_eq!(
        check_size(&l, Some(449 * MB), Some(45.0), 1),
        SizeCheck::TooSmall
    );
    assert_eq!(
        check_size(&l, Some(901 * MB), Some(45.0), 1),
        SizeCheck::TooLarge
    );
}

#[test]
fn an_unknown_runtime_counts_as_110_minutes() {
    let l = limits(10.0, None, Some(20.0));
    assert_eq!(DEFAULT_RUNTIME_MINUTES, 110.0);
    assert_eq!(check_size(&l, Some(1100 * MB), None, 1), SizeCheck::Pass);
    assert_eq!(
        check_size(&l, Some(1099 * MB), None, 1),
        SizeCheck::TooSmall
    );
    assert_eq!(
        check_size(&l, Some(2201 * MB), None, 1),
        SizeCheck::TooLarge
    );
    // A runtime that is not usable counts as unknown.
    assert_eq!(
        check_size(&l, Some(1099 * MB), Some(0.0), 1),
        SizeCheck::TooSmall
    );
    assert_eq!(
        check_size(&l, Some(1099 * MB), Some(f64::NAN), 1),
        SizeCheck::TooSmall
    );
}

#[test]
fn a_season_pack_multiplies_the_runtime() {
    let l = limits(10.0, None, Some(20.0));
    // 10 episodes of 45 minutes: 4500 MB to 9000 MB.
    assert_eq!(
        check_size(&l, Some(4500 * MB), Some(45.0), 10),
        SizeCheck::Pass
    );
    assert_eq!(
        check_size(&l, Some(4499 * MB), Some(45.0), 10),
        SizeCheck::TooSmall
    );
    assert_eq!(
        check_size(&l, Some(9001 * MB), Some(45.0), 10),
        SizeCheck::TooLarge
    );
    // The same size is far too large for a single episode.
    assert_eq!(
        check_size(&l, Some(4500 * MB), Some(45.0), 1),
        SizeCheck::TooLarge
    );
    // 0 episodes counts as 1.
    assert_eq!(
        check_size(&l, Some(450 * MB), Some(45.0), 0),
        SizeCheck::Pass
    );
}

#[test]
fn no_maximum_means_no_upper_bound() {
    let l = limits(10.0, None, None);
    assert_eq!(
        check_size(&l, Some(u64::MAX / 4), Some(45.0), 1),
        SizeCheck::Pass
    );
}

#[test]
fn distance_from_preferred_needs_both_sides() {
    let l = limits(0.0, Some(10.0), None);
    let d = distance_from_preferred(&l, Some(550 * MB), Some(50.0), 1).unwrap();
    assert!((d - 1.0).abs() < 1e-9);
    assert_eq!(distance_from_preferred(&l, None, Some(50.0), 1), None);
    assert_eq!(
        distance_from_preferred(&limits(0.0, None, None), Some(MB), None, 1),
        None
    );
}

#[test]
fn limits_validation_reaches_every_error() {
    assert_eq!(
        limits(-1.0, None, None).validate(),
        Err(LimitsError::NotANumber)
    );
    assert_eq!(
        limits(0.0, Some(f64::NAN), None).validate(),
        Err(LimitsError::NotANumber)
    );
    assert_eq!(
        limits(0.0, None, Some(f64::INFINITY)).validate(),
        Err(LimitsError::NotANumber)
    );
    assert_eq!(
        limits(5.0, Some(2.0), None).validate(),
        Err(LimitsError::MinAbove)
    );
    assert_eq!(
        limits(5.0, None, Some(2.0)).validate(),
        Err(LimitsError::MinAbove)
    );
    assert_eq!(
        limits(0.0, Some(9.0), Some(2.0)).validate(),
        Err(LimitsError::PreferredAbove)
    );
    assert_eq!(limits(2.0, Some(2.0), Some(2.0)).validate(), Ok(()));
    for e in [
        LimitsError::NotANumber,
        LimitsError::MinAbove,
        LimitsError::PreferredAbove,
    ] {
        assert!(!e.text().is_empty());
    }
}

// --- profiles ------------------------------------------------------------------

#[test]
fn rank_is_the_item_position_and_a_group_ties() {
    let p = profile();
    assert_eq!(p.rank(Sdtv), Some(0));
    assert_eq!(p.rank(WebDl720p), Some(1));
    assert_eq!(p.rank(WebDl1080p), Some(2));
    assert_eq!(p.rank(WebRip1080p), Some(2));
    assert_eq!(p.rank(Bluray1080p), Some(3));
    // Outside the profile ranks below every item.
    assert_eq!(p.rank(Cam), None);
    assert!(p.rank(Cam) < p.rank(Sdtv));
}

#[test]
fn allows_follows_the_flag_and_membership() {
    let mut p = profile();
    p.items[3].allowed = false;
    assert!(p.allows(WebDl1080p));
    assert!(!p.allows(Bluray1080p));
    assert!(!p.allows(Cam));
}

#[test]
fn the_good_profile_is_valid() {
    assert_eq!(profile().validate(), Ok(()));
}

#[test]
fn every_profile_error_is_reachable() {
    let bad = |f: &dyn Fn(&mut Profile)| {
        let mut p = profile();
        f(&mut p);
        p.validate().unwrap_err()
    };
    assert_eq!(bad(&|p| p.name = "  ".into()), ProfileError::EmptyName);
    assert_eq!(bad(&|p| p.items.clear()), ProfileError::NoItems);
    assert_eq!(
        bad(&|p| p.items[1].qualities.clear()),
        ProfileError::EmptyItem(1)
    );
    assert_eq!(
        bad(&|p| p.items[2].name = None),
        ProfileError::UnnamedGroup(2)
    );
    assert_eq!(
        bad(&|p| p.items[2].name = Some(" ".into())),
        ProfileError::BadGroupName(2)
    );
    assert_eq!(
        bad(&|p| p.items[3] = group("web 1080P", &[Bluray1080p], true)),
        ProfileError::BadGroupName(3)
    );
    assert_eq!(
        bad(&|p| p.items[3] = item(WebRip1080p, true)),
        ProfileError::DuplicateQuality(WebRip1080p)
    );
    assert_eq!(
        bad(&|p| p.items.iter_mut().for_each(|i| i.allowed = false)),
        ProfileError::NothingAllowed
    );
    assert_eq!(bad(&|p| p.cutoff = 9), ProfileError::CutoffOutOfRange);
    assert_eq!(
        bad(&|p| p.items[2].allowed = false),
        ProfileError::CutoffNotAllowed
    );
    assert_eq!(
        bad(&|p| p.formats.min_upgrade = 0),
        ProfileError::MinUpgradeBelowOne
    );
    assert_eq!(
        bad(&|p| {
            p.formats.min = 50;
            p.formats.cutoff = 10;
        }),
        ProfileError::ScoreCutoffBelowMin
    );
    // The format score errors are in `format_tests.rs`.
}

#[test]
fn a_named_item_of_one_quality_is_valid_and_errors_have_text() {
    let mut p = profile();
    p.items[0] = group("Standard", &[Sdtv], true);
    assert_eq!(p.validate(), Ok(()));
    for e in [
        ProfileError::EmptyName,
        ProfileError::NoItems,
        ProfileError::EmptyItem(0),
        ProfileError::UnnamedGroup(0),
        ProfileError::BadGroupName(0),
        ProfileError::DuplicateQuality(Sdtv),
        ProfileError::NothingAllowed,
        ProfileError::CutoffOutOfRange,
        ProfileError::CutoffNotAllowed,
        ProfileError::MinUpgradeBelowOne,
        ProfileError::ScoreCutoffBelowMin,
    ] {
        assert!(!e.to_string().is_empty());
        assert!(!e.code().is_empty());
    }
}

fn sized(q: Quality, l: SizeLimits) -> QualitySize {
    QualitySize {
        quality: q,
        limits: l,
    }
}

#[test]
fn size_limits_of_a_profile_are_checked() {
    let ok = limits(5.0, Some(10.0), Some(20.0));
    let bad = |sizes: Vec<QualitySize>| {
        let mut p = profile();
        p.sizes = sizes;
        p.validate()
    };
    // A quality inside a group, and one alone, may have limits.
    assert_eq!(bad(vec![sized(WebRip1080p, ok), sized(Sdtv, ok)]), Ok(()));
    assert_eq!(
        bad(vec![sized(Cam, ok)]),
        Err(ProfileError::SizeNotInProfile(Cam))
    );
    assert_eq!(
        bad(vec![sized(Sdtv, ok), sized(Sdtv, ok)]),
        Err(ProfileError::DuplicateSize(Sdtv))
    );
    assert_eq!(
        bad(vec![sized(Sdtv, limits(30.0, None, Some(20.0)))]),
        Err(ProfileError::InvalidSize(Sdtv, LimitsError::MinAbove))
    );
    assert_eq!(
        bad(vec![sized(Sdtv, limits(-1.0, None, None))]),
        Err(ProfileError::InvalidSize(Sdtv, LimitsError::NotANumber))
    );
    let e = ProfileError::InvalidSize(Sdtv, LimitsError::PreferredAbove);
    assert_eq!(e.quality(), Some(Sdtv));
    assert_eq!(e.code(), "invalid_size");
    assert_eq!(ProfileError::DuplicateSize(Sdtv).code(), "duplicate_size");
    assert_eq!(
        ProfileError::SizeNotInProfile(Cam).code(),
        "size_not_in_profile"
    );
    assert_eq!(ProfileError::NothingAllowed.quality(), None);
    for e in [
        e,
        ProfileError::DuplicateSize(Sdtv),
        ProfileError::SizeNotInProfile(Cam),
    ] {
        assert!(!e.to_string().is_empty());
    }
    for e in [
        LimitsError::NotANumber,
        LimitsError::MinAbove,
        LimitsError::PreferredAbove,
    ] {
        assert!(!e.code().is_empty());
    }
}

#[test]
fn a_profile_without_sizes_in_its_body_has_none() {
    let p: Profile = serde_json::from_str(
        r#"{"name":"x","items":[{"qualities":["sdtv"],"allowed":true}],"cutoff":0,"upgrade_allowed":false}"#,
    )
    .unwrap();
    assert!(p.sizes.is_empty());
    let with: Profile = serde_json::from_str(
        r#"{"name":"x","items":[{"qualities":["sdtv"],"allowed":true}],"cutoff":0,"upgrade_allowed":false,
            "sizes":[{"quality":"sdtv","min":1,"preferred":null,"max":9}]}"#,
    )
    .unwrap();
    assert_eq!(with.sizes, vec![sized(Sdtv, limits(1.0, None, Some(9.0)))]);
    assert_eq!(with.validate(), Ok(()));
    let json = serde_json::to_value(&with).unwrap();
    assert_eq!(
        json["sizes"][0],
        serde_json::json!({"quality":"sdtv","min":1.0,"preferred":null,"max":9.0})
    );
    // A group name is not a quality: the body does not decode.
    assert!(serde_json::from_str::<Profile>(
        r#"{"name":"x","items":[{"qualities":["sdtv"],"allowed":true}],"cutoff":0,"upgrade_allowed":false,
            "sizes":[{"quality":"WEB 1080p","min":1,"preferred":null,"max":9}]}"#,
    )
    .is_err());
}

#[test]
fn a_profile_round_trips_through_json() {
    let p = profile();
    let json = serde_json::to_value(&p).unwrap();
    assert_eq!(
        json["items"][0],
        serde_json::json!({"qualities": ["sdtv"], "allowed": true})
    );
    assert_eq!(json["items"][2]["name"], "WEB 1080p");
    assert_eq!(serde_json::from_value::<Profile>(json).unwrap(), p);
    // `formats` may be missing: it takes the defaults.
    let p2: Profile = serde_json::from_str(
        r#"{"name":"x","items":[{"qualities":["sdtv"],"allowed":true}],"cutoff":0,"upgrade_allowed":false}"#,
    )
    .unwrap();
    assert_eq!(p2.formats, FormatScores::default());
}

#[test]
fn cutoff_met_with_and_without_a_score_cutoff() {
    let mut p = profile();
    // Quality alone: the group is the cutoff.
    assert!(!p.cutoff_met(WebDl720p, 1000));
    assert!(p.cutoff_met(WebRip1080p, 0));
    assert!(p.cutoff_met(Bluray1080p, 0));
    assert!(
        !p.cutoff_met(Cam, 0),
        "a quality outside the profile never meets it"
    );
    // With a score cutoff, the score must reach it as well.
    p.formats.cutoff = 100;
    assert!(!p.cutoff_met(WebDl1080p, 99));
    assert!(p.cutoff_met(WebDl1080p, 100));
    assert!(!p.cutoff_met(WebDl720p, 500));
}

// --- upgrade rules: one test per reason ------------------------------------------

#[test]
fn row_1_better_quality_below_the_cutoff() {
    let r = is_upgrade(
        &profile(),
        &held(Sdtv),
        &held(WebDl720p),
        Propers::default(),
    );
    assert_eq!(r, Reason::BetterQuality);
    assert!(r.accepts());
    // Also when upgrades are off: the cutoff is not met yet.
    let mut p = profile();
    p.upgrade_allowed = false;
    assert_eq!(
        is_upgrade(&p, &held(Sdtv), &held(WebDl720p), Propers::default()),
        Reason::BetterQuality
    );
    // A file outside the profile is replaced by anything in it.
    assert_eq!(
        is_upgrade(&profile(), &held(Cam), &held(Sdtv), Propers::default()),
        Reason::BetterQuality
    );
}

#[test]
fn row_2_worse_quality() {
    let r = is_upgrade(
        &profile(),
        &held(Bluray1080p),
        &held(WebDl720p),
        Propers::default(),
    );
    assert_eq!(r, Reason::WorseQuality);
    assert!(!r.accepts());
    // A release outside the profile ranks lowest.
    assert_eq!(
        is_upgrade(&profile(), &held(Sdtv), &held(Cam), Propers::default()),
        Reason::WorseQuality
    );
}

#[test]
fn row_3_better_revision_of_the_same_quality() {
    let p = profile();
    let file = held(WebDl1080p);
    assert_eq!(
        is_upgrade(
            &p,
            &file,
            &revised(WebDl1080p, 2, 0),
            Propers::PreferAndUpgrade
        ),
        Reason::BetterRevision
    );
    // A REAL counts before the version.
    assert_eq!(
        is_upgrade(
            &p,
            &revised(WebDl1080p, 2, 0),
            &revised(WebDl1080p, 1, 1),
            Propers::PreferAndUpgrade
        ),
        Reason::BetterRevision
    );
    // It applies even at the cutoff, and even when the profile forbids upgrades.
    let mut off = profile();
    off.upgrade_allowed = false;
    assert_eq!(
        is_upgrade(
            &off,
            &file,
            &revised(WebDl1080p, 2, 0),
            Propers::PreferAndUpgrade
        ),
        Reason::BetterRevision
    );
}

#[test]
fn propers_settings_that_do_not_upgrade() {
    let p = profile();
    let file = held(WebDl1080p);
    let proper = revised(WebDl1080p, 2, 0);
    // With no format gain, the proper falls through to the score rows.
    assert_eq!(
        is_upgrade(&p, &file, &proper, Propers::DoNotUpgrade),
        Reason::FormatScoreNotHigher
    );
    assert_eq!(
        is_upgrade(&p, &file, &proper, Propers::DoNotPrefer),
        Reason::FormatScoreNotHigher
    );
}

#[test]
fn row_4_upgrades_disabled() {
    let mut p = profile();
    p.upgrade_allowed = false;
    let r = is_upgrade(
        &p,
        &held(WebDl1080p),
        &held(Bluray1080p),
        Propers::default(),
    );
    assert_eq!(r, Reason::UpgradesDisabled);
    assert!(!r.accepts());
}

#[test]
fn row_5_worse_revision() {
    let r = is_upgrade(
        &profile(),
        &revised(WebDl1080p, 2, 0),
        &held(WebDl1080p),
        Propers::PreferAndUpgrade,
    );
    assert_eq!(r, Reason::WorseRevision);
    // The same with "do not upgrade", but not with "do not prefer".
    assert_eq!(
        is_upgrade(
            &profile(),
            &revised(WebDl1080p, 2, 0),
            &held(WebDl1080p),
            Propers::DoNotUpgrade
        ),
        Reason::WorseRevision
    );
    assert_eq!(
        is_upgrade(
            &profile(),
            &revised(WebDl1080p, 2, 0),
            &held(WebDl1080p),
            Propers::DoNotPrefer
        ),
        Reason::FormatScoreNotHigher
    );
}

#[test]
fn row_6_better_quality_but_the_cutoff_is_met() {
    let r = is_upgrade(
        &profile(),
        &held(WebDl1080p),
        &held(Bluray1080p),
        Propers::default(),
    );
    assert_eq!(r, Reason::CutoffMet);
    assert!(!r.accepts());
}

#[test]
fn row_7_format_score_not_higher() {
    let p = profile();
    assert_eq!(
        is_upgrade(
            &p,
            &scored(WebDl1080p, 10),
            &scored(WebDl1080p, 10),
            Propers::default()
        ),
        Reason::FormatScoreNotHigher
    );
    assert_eq!(
        is_upgrade(
            &p,
            &scored(WebDl1080p, 10),
            &scored(WebRip1080p, 5),
            Propers::default()
        ),
        Reason::FormatScoreNotHigher
    );
}

#[test]
fn row_8_the_file_is_at_the_format_cutoff() {
    let mut p = profile();
    p.formats.cutoff = 50;
    let r = is_upgrade(
        &p,
        &scored(WebDl1080p, 50),
        &scored(WebDl1080p, 80),
        Propers::default(),
    );
    assert_eq!(r, Reason::FormatCutoffMet);
    // Below the cutoff it goes on to the next rule.
    assert_eq!(
        is_upgrade(
            &p,
            &scored(WebDl1080p, 49),
            &scored(WebDl1080p, 80),
            Propers::default()
        ),
        Reason::BetterFormatScore
    );
}

#[test]
fn row_9_the_gain_is_too_small() {
    let mut p = profile();
    p.formats.min_upgrade = 10;
    assert_eq!(
        is_upgrade(
            &p,
            &scored(WebDl1080p, 0),
            &scored(WebDl1080p, 9),
            Propers::default()
        ),
        Reason::FormatGainTooSmall
    );
    assert_eq!(
        is_upgrade(
            &p,
            &scored(WebDl1080p, 0),
            &scored(WebDl1080p, 10),
            Propers::default()
        ),
        Reason::BetterFormatScore
    );
}

#[test]
fn row_10_a_higher_format_score_within_a_group() {
    let r = is_upgrade(
        &profile(),
        &scored(WebRip1080p, 0),
        &scored(WebDl1080p, 5),
        Propers::default(),
    );
    assert_eq!(r, Reason::BetterFormatScore);
    assert!(r.accepts());
}

#[test]
fn every_reason_has_a_unique_code_and_text() {
    let mut codes: Vec<&str> = Reason::ALL.iter().map(|r| r.code()).collect();
    codes.sort_unstable();
    codes.dedup();
    assert_eq!(codes.len(), Reason::ALL.len());
    assert!(Reason::ALL.iter().all(|r| !r.text().is_empty()));
    assert_eq!(Reason::ALL.iter().filter(|r| r.accepts()).count(), 3);
    assert_eq!(
        serde_json::to_string(&Reason::CutoffMet).unwrap(),
        "\"cutoff_met\""
    );
    assert_eq!(Reason::CutoffMet.code(), "cutoff_met");
}
