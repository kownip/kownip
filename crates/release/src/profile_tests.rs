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

// --- the quality list --------------------------------------------------------

// --- sizes ---------------------------------------------------------------------

fn limits(min: f64, preferred: Option<f64>, max: Option<f64>) -> SizeLimits {
    SizeLimits {
        min,
        preferred,
        max,
    }
}

// --- profiles ------------------------------------------------------------------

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

// --- upgrade rules: one test per reason ------------------------------------------
