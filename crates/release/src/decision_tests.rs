//! Tests of the decision engine, the release profile terms and the ranking,
//! on a list of fake releases. No network, no clock.

use super::Quality::{Bluray1080p, Sdtv, WebDl1080p, WebDl720p, WebRip1080p};
use super::*;

const GB: u64 = 1_073_741_824;

const WEB: &str = "The.Movie.2020.1080p.WEB-DL.DDP5.1.H.264-GRP";
const BLURAY: &str = "The.Movie.2020.1080p.BluRay.x264-GRP";
const WEB720: &str = "The.Movie.2020.720p.WEB-DL.DDP5.1.H.264-GRP";

fn item(q: Quality, allowed: bool) -> Item {
    Item {
        name: None,
        qualities: vec![q],
        allowed,
    }
}

fn custom(name: &str, kind: Kind) -> CustomFormat {
    CustomFormat {
        name: name.into(),
        conditions: vec![Condition {
            name: String::new(),
            kind,
            negate: false,
            required: false,
        }],
        include_in_name: false,
    }
}

/// Everything a context borrows, owned in one place.
struct Fixture {
    profile: Profile,
    formats: FormatSet,
    terms: TermSet,
    limits: Vec<(Quality, SizeLimits)>,
    blocklist: Vec<Blocked>,
    held: Option<Held>,
    propers: Propers,
    preferred_protocol: Option<Protocol>,
    prefer_indexer_flags: bool,
    anime: bool,
}

impl Fixture {
    /// SDTV (not allowed), 720p WEB, a 1080p WEB group, 1080p Blu-ray; the
    /// cutoff is the WEB group. Two custom formats: `hdr` (+30) and `bad` (-100).
    fn new() -> Fixture {
        let hdr = custom(
            "HDR",
            Kind::Title {
                pattern: r"\bHDR\b".into(),
            },
        );
        let bad = custom(
            "Bad group",
            Kind::Group {
                pattern: "^BAD$".into(),
            },
        );
        Fixture {
            profile: Profile {
                name: "HD".into(),
                items: vec![
                    item(Sdtv, false),
                    item(WebDl720p, true),
                    Item {
                        name: Some("WEB 1080p".into()),
                        qualities: vec![WebDl1080p, WebRip1080p],
                        allowed: true,
                    },
                    item(Bluray1080p, true),
                ],
                cutoff: 2,
                upgrade_allowed: true,
                formats: FormatScores::default(),
                scores: vec![
                    FormatScore {
                        format: "hdr".into(),
                        score: 30,
                    },
                    FormatScore {
                        format: "bad".into(),
                        score: -100,
                    },
                ],
                sizes: Vec::new(),
            },
            formats: FormatSet::new([("hdr", &hdr), ("bad", &bad)]),
            terms: TermSet::default(),
            limits: Vec::new(),
            blocklist: Vec::new(),
            held: None,
            propers: Propers::default(),
            preferred_protocol: None,
            prefer_indexer_flags: false,
            anime: false,
        }
    }

    fn ctx(&self) -> Context<'_> {
        Context {
            profile: &self.profile,
            formats: &self.formats,
            terms: &self.terms,
            limits: &self.limits,
            runtime_minutes: Some(100.0),
            blocklist: &self.blocklist,
            held: self.held,
            propers: self.propers,
            preferred_protocol: self.preferred_protocol,
            prefer_indexer_flags: self.prefer_indexer_flags,
            anime: self.anime,
        }
    }

    fn decide(&self, name: &str) -> Decision {
        decide(&self.ctx(), &Release::new(name, Protocol::Usenet))
    }

    fn codes(&self, name: &str) -> Vec<RejectionCode> {
        self.decide(name)
            .rejections
            .iter()
            .map(|r| r.code)
            .collect()
    }
}

fn profile_of(name: &str, required: &[&str], ignored: &[&str]) -> ReleaseProfile {
    ReleaseProfile {
        name: name.into(),
        enabled: true,
        required: required.iter().map(|s| s.to_string()).collect(),
        ignored: ignored.iter().map(|s| s.to_string()).collect(),
    }
}

// --- accepted --------------------------------------------------------------------

#[test]
fn a_clean_release_is_accepted_with_its_quality_and_score() {
    let f = Fixture::new();
    let d = f.decide("The.Movie.2020.1080p.WEB-DL.HDR.H.265-GRP");
    assert!(d.accepted(), "{:?}", d.rejections);
    assert_eq!(d.quality, WebDl1080p);
    assert_eq!(d.score, 30);
    assert_eq!(d.matched, vec!["hdr".to_string()]);
    assert_eq!(d.upgrade, None, "no file, so no upgrade check");
}

// --- group 1: parse --------------------------------------------------------------

#[test]
fn unreadable_names_are_refused_with_a_text_each() {
    let f = Fixture::new();
    for name in ["...", "a1b2c3d4e5f6a7b8c9d0e1f2", "Some.Post.password.yEnc"] {
        let d = f.decide(name);
        assert_eq!(d.rejections.len(), 1, "{name}");
        assert_eq!(d.rejections[0].code, RejectionCode::UnableToParse);
        assert!(!d.rejections[0].text.is_empty());
        assert!(d.matched.is_empty());
    }
}

// --- group 2: content ------------------------------------------------------------

#[test]
fn a_quality_the_profile_refuses_or_lacks_is_not_allowed() {
    let f = Fixture::new();
    // SDTV is in the profile, not allowed; DVD is not in the profile at all.
    assert_eq!(
        f.codes("The.Movie.2020.SDTV.XviD-GRP"),
        vec![RejectionCode::QualityNotAllowed]
    );
    assert_eq!(
        f.codes("The.Movie.2020.DVD.x264-GRP"),
        vec![RejectionCode::QualityNotAllowed]
    );
    let text = &f.decide("The.Movie.2020.DVD.x264-GRP").rejections[0].text;
    assert!(text.contains("HD"), "names the profile: {text}");
}

#[test]
fn a_score_below_the_minimum_is_refused_and_the_minimum_itself_passes() {
    let mut f = Fixture::new();
    // The `bad` group scores -100.
    let name = "The.Movie.2020.1080p.WEB-DL.H.264-BAD";
    assert_eq!(f.decide(name).score, -100);
    assert_eq!(f.codes(name), vec![RejectionCode::BelowMinimumScore]);
    f.profile.formats.min = -100;
    assert!(f.decide(name).accepted(), "equal to the minimum passes");
    f.profile.formats.min = -99;
    assert_eq!(f.codes(name), vec![RejectionCode::BelowMinimumScore]);
}

#[test]
fn size_is_checked_against_the_limits_of_the_quality_and_the_runtime() {
    let mut f = Fixture::new();
    // 100 minutes: 10 to 50 MB per minute is 1000 to 5000 MB.
    f.limits = vec![(
        WebDl1080p,
        SizeLimits {
            min: 10.0,
            preferred: Some(30.0),
            max: Some(50.0),
        },
    )];
    let at = |size_bytes: Option<u64>| {
        let mut r = Release::new(WEB, Protocol::Usenet);
        r.size_bytes = size_bytes;
        decide(&f.ctx(), &r)
            .rejections
            .iter()
            .map(|x| x.code)
            .collect::<Vec<_>>()
    };
    assert_eq!(at(Some(GB / 2)), vec![RejectionCode::BelowMinimumSize]);
    assert_eq!(at(Some(10 * GB)), vec![RejectionCode::AboveMaximumSize]);
    assert_eq!(at(Some(2 * GB)), Vec::<RejectionCode>::new());
    assert_eq!(
        at(None),
        Vec::<RejectionCode>::new(),
        "an unknown size passes"
    );
    // A quality with no limits has none to break.
    let mut r = Release::new(BLURAY, Protocol::Usenet);
    r.size_bytes = Some(1);
    assert!(decide(&f.ctx(), &r).accepted());
    // A season pack of ten episodes has ten runtimes.
    let mut pack = Release::new(WEB, Protocol::Usenet);
    pack.size_bytes = Some(20 * GB);
    assert_eq!(
        decide(&f.ctx(), &pack).rejections[0].code,
        RejectionCode::AboveMaximumSize
    );
    pack.episode_count = 10;
    assert!(decide(&f.ctx(), &pack).accepted());
}

#[test]
fn required_terms_need_one_of_them_in_every_profile_that_has_some() {
    let mut f = Fixture::new();
    f.terms = TermSet::new(&[
        profile_of("Groups", &["GRP", "/other.?group/"], &[]),
        profile_of("Audio", &["atmos"], &[]),
    ]);
    // GRP satisfies the first profile; nothing satisfies the second.
    let d = f.decide("The.Movie.2020.1080p.WEB-DL.H.264-GRP");
    assert_eq!(d.rejections.len(), 1);
    assert_eq!(d.rejections[0].code, RejectionCode::MustContainMissing);
    assert!(d.rejections[0].text.contains("Audio") && d.rejections[0].text.contains("atmos"));
    // Both are met: a plain term in any case, and the second profile's term.
    assert!(f
        .decide("The.Movie.2020.1080p.WEB-DL.Atmos.H.264-grp")
        .accepted());
    // A term that is a regular expression.
    assert!(f
        .decide("The.Movie.2020.1080p.WEB-DL.Atmos.H.264-Other.Group")
        .accepted());
}

#[test]
fn ignored_terms_refuse_and_a_disabled_profile_asks_nothing() {
    let mut f = Fixture::new();
    f.terms = TermSet::new(&[profile_of(
        "No hard subs",
        &[],
        &["hardcoded", "/\\bkorsub\\b/i"],
    )]);
    assert!(f.decide(WEB).accepted());
    let d = f.decide("The.Movie.2020.1080p.WEB-DL.Hardcoded.H.264-GRP");
    assert_eq!(d.rejections.len(), 1);
    assert_eq!(d.rejections[0].code, RejectionCode::ContainsIgnoredTerm);
    assert!(d.rejections[0].text.contains("hardcoded"));
    assert_eq!(
        f.codes("The.Movie.2020.1080p.WEB-DL.KORSUB.H.264-GRP"),
        vec![RejectionCode::ContainsIgnoredTerm]
    );

    let mut off = profile_of("No web", &["never-present"], &["web-dl"]);
    off.enabled = false;
    f.terms = TermSet::new(&[off]);
    assert!(f.decide(WEB).accepted());
}

#[test]
fn every_refusal_of_the_content_group_is_returned_together() {
    let mut f = Fixture::new();
    f.terms = TermSet::new(&[profile_of("Strict", &["atmos"], &["web-dl"])]);
    f.profile.formats.min = 10;
    // DVD is not allowed, the score 0 is below 10, "atmos" is missing... and
    // an ignored term is in the name.
    let codes = f.codes("The.Movie.2020.DVD.WEB-DL.x264-GRP");
    assert_eq!(
        codes,
        vec![
            RejectionCode::QualityNotAllowed,
            RejectionCode::BelowMinimumScore,
            RejectionCode::MustContainMissing,
            RejectionCode::ContainsIgnoredTerm,
        ]
    );
}

// --- group 3: source -------------------------------------------------------------

#[test]
fn the_blocklist_matches_a_usenet_name_and_a_torrent_hash() {
    let mut f = Fixture::new();
    f.blocklist = vec![
        Blocked {
            title: WEB.to_lowercase(),
            info_hash: None,
        },
        Blocked {
            title: "A.Different.Name".into(),
            info_hash: Some("ABCDEF0123".into()),
        },
    ];
    assert_eq!(
        f.codes(WEB),
        vec![RejectionCode::Blocklisted],
        "name, any case"
    );
    assert!(f.decide(BLURAY).accepted(), "another release is free");
    let mut torrent = Release::new(BLURAY, Protocol::Torrent);
    torrent.info_hash = Some("abcdef0123".into());
    assert_eq!(
        decide(&f.ctx(), &torrent).rejections[0].code,
        RejectionCode::Blocklisted
    );
    // A torrent with another hash is a different release, even with the same name as an entry.
    let mut other = Release::new("A.Different.Name.2020.1080p.BluRay-GRP", Protocol::Torrent);
    other.info_hash = Some("0000".into());
    assert!(decide(&f.ctx(), &other).accepted());
}

#[test]
fn an_earlier_group_ends_the_run() {
    let mut f = Fixture::new();
    f.blocklist = vec![Blocked {
        title: "The.Movie.2020.DVD.x264-GRP".into(),
        info_hash: None,
    }];
    // The quality is refused; the blocklist is never looked at.
    assert_eq!(
        f.codes("The.Movie.2020.DVD.x264-GRP"),
        vec![RejectionCode::QualityNotAllowed]
    );
    // With no file, the disk group never runs either.
    f.held = Some(Held {
        quality: Bluray1080p,
        ..Held::default()
    });
    f.blocklist = vec![Blocked {
        title: WEB.into(),
        info_hash: None,
    }];
    assert_eq!(
        f.codes(WEB),
        vec![RejectionCode::Blocklisted],
        "blocked before the upgrade check"
    );
}

// --- group 4: the file the title has ---------------------------------------------

fn held(quality: Quality) -> Held {
    Held {
        quality,
        ..Held::default()
    }
}

#[test]
fn an_upgrade_over_the_file_is_accepted_and_says_why() {
    let mut f = Fixture::new();
    f.held = Some(held(WebDl720p));
    let d = f.decide(WEB);
    assert!(d.accepted());
    assert_eq!(d.upgrade, Some(Reason::BetterQuality));
}

#[test]
fn each_upgrade_refusal_is_returned_as_its_own_code() {
    // The file, the release and the setting that make each reason.
    type Case = (
        &'static str,
        Box<dyn Fn(&mut Fixture)>,
        &'static str,
        Reason,
    );
    let cases: Vec<Case> = vec![
        (
            "worse quality",
            Box::new(|f| f.held = Some(held(Bluray1080p))),
            WEB,
            Reason::WorseQuality,
        ),
        (
            "upgrades off",
            Box::new(|f| {
                f.profile.upgrade_allowed = false;
                f.held = Some(held(WebDl1080p));
            }),
            "The.Movie.2020.1080p.WEB-DL.HDR.H.264-GRP",
            Reason::UpgradesDisabled,
        ),
        (
            "worse revision",
            Box::new(|f| {
                f.held = Some(Held {
                    revision: Revision {
                        version: 2,
                        real: 0,
                        repack: true,
                    },
                    ..held(WebDl1080p)
                })
            }),
            WEB,
            Reason::WorseRevision,
        ),
        (
            "cutoff met",
            Box::new(|f| f.held = Some(held(WebDl1080p))),
            BLURAY,
            Reason::CutoffMet,
        ),
        (
            "score not higher",
            Box::new(|f| f.held = Some(held(WebDl1080p))),
            WEB,
            Reason::FormatScoreNotHigher,
        ),
        (
            "score cutoff met",
            Box::new(|f| {
                f.profile.formats.cutoff = 20;
                f.held = Some(Held {
                    format_score: 25,
                    ..held(WebDl1080p)
                });
            }),
            "The.Movie.2020.1080p.WEB-DL.HDR.H.264-GRP",
            Reason::FormatCutoffMet,
        ),
        (
            "gain too small",
            Box::new(|f| {
                f.profile.formats.min_upgrade = 40;
                f.held = Some(held(WebDl1080p));
            }),
            "The.Movie.2020.1080p.WEB-DL.HDR.H.264-GRP",
            Reason::FormatGainTooSmall,
        ),
    ];
    for (what, setup, name, reason) in cases {
        let mut f = Fixture::new();
        setup(&mut f);
        let d = f.decide(name);
        assert_eq!(d.upgrade, Some(reason), "{what}");
        assert_eq!(d.rejections.len(), 1, "{what}: {:?}", d.rejections);
        assert_eq!(
            d.rejections[0].code,
            RejectionCode::Upgrade(reason),
            "{what}"
        );
        assert_eq!(d.rejections[0].text, reason.text());
    }
}

#[test]
fn a_custom_format_score_changes_the_upgrade_result() {
    let mut f = Fixture::new();
    let name = "The.Movie.2020.1080p.WEB-DL.HDR.H.264-GRP";
    f.held = Some(held(WebDl1080p));
    assert_eq!(
        f.decide(name).upgrade,
        Some(Reason::BetterFormatScore),
        "30 over 0"
    );
    // The file already has the HDR score: the same release is no gain.
    f.held = Some(Held {
        format_score: 30,
        ..held(WebDl1080p)
    });
    assert_eq!(
        f.codes(name),
        vec![RejectionCode::Upgrade(Reason::FormatScoreNotHigher)]
    );
}

#[test]
fn the_file_is_scored_like_a_release_with_score_of() {
    let f = Fixture::new();
    let file = Release::new(
        "The.Movie.2020.1080p.WEB-DL.HDR.H.265-GRP",
        Protocol::Usenet,
    );
    let (score, matched) = score_of(&f.profile, &f.formats, &file);
    assert_eq!((score, matched), (30, vec!["hdr".to_string()]));
}

// --- every code is reachable -----------------------------------------------------

#[test]
fn every_rejection_code_is_reachable_and_has_text() {
    // One scenario per code: the code a scenario must produce.
    let mut seen = std::collections::HashSet::new();
    let mut run = |setup: &dyn Fn(&mut Fixture), name: &str| {
        let mut f = Fixture::new();
        setup(&mut f);
        for r in f.decide(name).rejections {
            assert!(!r.text.is_empty(), "{:?}", r.code);
            assert!(!r.code.code().is_empty());
            seen.insert(r.code);
        }
    };
    run(&|_| {}, "...");
    run(&|_| {}, "The.Movie.2020.DVD.x264-GRP");
    run(&|_| {}, "The.Movie.2020.1080p.WEB-DL.H.264-BAD");
    run(
        &|f| {
            f.limits = vec![(
                WebDl1080p,
                SizeLimits {
                    min: 1.0,
                    preferred: None,
                    max: Some(2.0),
                },
            )];
        },
        WEB,
    ); // unknown size passes; the next two set the size on the release instead
    run(
        &|f| f.terms = TermSet::new(&[profile_of("r", &["zzz"], &["web-dl"])]),
        WEB,
    );
    run(
        &|f| {
            f.blocklist = vec![Blocked {
                title: WEB.into(),
                info_hash: None,
            }];
        },
        WEB,
    );
    run(&|f| f.held = Some(held(Bluray1080p)), WEB);
    run(
        &|f| {
            f.profile.upgrade_allowed = false;
            f.held = Some(held(WebDl1080p));
        },
        WEB,
    );
    run(
        &|f| {
            f.held = Some(Held {
                revision: Revision {
                    version: 2,
                    real: 0,
                    repack: true,
                },
                ..held(WebDl1080p)
            })
        },
        WEB,
    );
    run(&|f| f.held = Some(held(WebDl1080p)), BLURAY);
    run(&|f| f.held = Some(held(WebDl1080p)), WEB);
    run(
        &|f| {
            f.profile.formats.cutoff = 20;
            f.held = Some(Held {
                format_score: 25,
                ..held(WebDl1080p)
            });
        },
        "The.Movie.2020.1080p.WEB-DL.HDR.H.264-GRP",
    );
    run(
        &|f| {
            f.profile.formats.min_upgrade = 40;
            f.held = Some(held(WebDl1080p));
        },
        "The.Movie.2020.1080p.WEB-DL.HDR.H.264-GRP",
    );
    // The two size codes need a size on the release.
    let mut f = Fixture::new();
    f.limits = vec![(
        WebDl1080p,
        SizeLimits {
            min: 10.0,
            preferred: None,
            max: Some(50.0),
        },
    )];
    for size in [GB / 2, 10 * GB] {
        let mut r = Release::new(WEB, Protocol::Usenet);
        r.size_bytes = Some(size);
        for x in decide(&f.ctx(), &r).rejections {
            seen.insert(x.code);
        }
    }
    for code in RejectionCode::all() {
        assert!(seen.contains(&code), "no test reaches {code:?}");
    }
    // Codes are unique and the upgrade codes are the refusing reasons.
    let all = RejectionCode::all();
    let codes: std::collections::HashSet<_> = all.iter().map(|c| c.code()).collect();
    assert_eq!(codes.len(), all.len());
    assert_eq!(
        all.len(),
        8 + Reason::ALL.iter().filter(|r| !r.accepts()).count()
    );
}

// --- release profile terms -------------------------------------------------------

#[test]
fn terms_are_plain_or_slash_delimited_expressions() {
    let p = profile_of("t", &[], &["a.b", "/a.b/", "/COLOR/i"]);
    let set = TermSet::new(&[p]);
    // The plain term "a.b" is text: the dot is a dot.
    assert_eq!(set.check("xxA.Bxx").ignored[0].1, vec!["a.b", "/a.b/",]);
    // ...and the expression "a.b" also matches "aXb", which the text does not.
    assert_eq!(set.check("aXb").ignored[0].1, vec!["/a.b/"]);
    assert_eq!(set.check("the colour").ignored.len(), 0);
    assert_eq!(set.check("THE COLOR").ignored[0].1, vec!["/COLOR/i"]);
    assert!(set.check("nothing here").passes());
}

#[test]
fn bad_release_profiles_are_refused_with_a_code_and_text() {
    let bad = |p: ReleaseProfile| CompiledProfile::new(&p).unwrap_err();
    assert_eq!(bad(profile_of(" ", &[], &[])), TermError::EmptyName);
    assert_eq!(
        bad(profile_of("x", &[" "], &[])),
        TermError::EmptyTerm("required", 0)
    );
    assert_eq!(
        bad(profile_of("x", &[], &["ok", "//"])),
        TermError::EmptyTerm("ignored", 1)
    );
    assert!(matches!(
        bad(profile_of("x", &["/(/"], &[])),
        TermError::BadPattern("required", 0, _)
    ));
    assert_eq!(
        bad(profile_of("x", &[], &["/a/g"])),
        TermError::UnknownFlag("ignored", 0, 'g')
    );
    let long = format!("/{}/", "a".repeat(MAX_PATTERN + 1));
    assert!(matches!(
        bad(profile_of("x", &[&long], &[])),
        TermError::BadPattern(..)
    ));
    let many: Vec<String> = (0..=MAX_TERMS).map(|i| format!("t{i}")).collect();
    let too_many = ReleaseProfile {
        name: "x".into(),
        enabled: true,
        required: many,
        ignored: Vec::new(),
    };
    assert_eq!(bad(too_many), TermError::TooManyTerms);
    for e in [
        TermError::EmptyName,
        TermError::TooManyTerms,
        TermError::EmptyTerm("required", 0),
        TermError::BadPattern("required", 0, "x".into()),
        TermError::UnknownFlag("required", 0, 'g'),
    ] {
        assert!(!e.to_string().is_empty());
        assert!(!e.code().is_empty());
    }
    // A stored profile that is not valid is skipped, not fatal.
    let set = TermSet::new(&[
        profile_of("bad", &["/(/"], &[]),
        profile_of("good", &[], &["zzz"]),
    ]);
    assert!(set.check("has zzz").missing.is_empty());
    assert_eq!(set.check("has zzz").ignored.len(), 1);
}

#[test]
fn a_hostile_expression_runs_in_linear_time() {
    // `(a+)+$` blows up a backtracking engine; this one has no backtracking.
    let set = TermSet::new(&[profile_of("t", &["/(a+)+$/"], &[])]);
    let name = format!("{}b", "a".repeat(50_000));
    assert!(!set.check(&name).missing.is_empty());
}

#[test]
fn release_profiles_round_trip_through_json() {
    let p = profile_of("No cams", &["x"], &["hdcam"]);
    let json = serde_json::to_string(&p).unwrap();
    assert_eq!(serde_json::from_str::<ReleaseProfile>(&json).unwrap(), p);
    let bare: ReleaseProfile = serde_json::from_str(r#"{"name":"n","enabled":true}"#).unwrap();
    assert!(bare.required.is_empty() && bare.ignored.is_empty());
    assert!(
        serde_json::from_str::<ReleaseProfile>(r#"{"name":"n","enabled":true,"extra":1}"#).is_err()
    );
}

// --- ranking ---------------------------------------------------------------------

/// The names of the accepted releases, best first.
fn ranked(f: &Fixture, releases: &[Release]) -> Vec<String> {
    let ctx = f.ctx();
    let decisions: Vec<Decision> = releases.iter().map(|r| decide(&ctx, r)).collect();
    let items: Vec<Decided<'_>> = releases
        .iter()
        .zip(&decisions)
        .map(|(release, decision)| Decided { release, decision })
        .collect();
    rank(&ctx, &items)
        .into_iter()
        .map(|i| releases[i].name.clone())
        .collect()
}

fn usenet(name: &str) -> Release {
    Release::new(name, Protocol::Usenet)
}

fn torrent(name: &str, seeders: u32, peers: u32) -> Release {
    let mut r = Release::new(name, Protocol::Torrent);
    r.seeders = Some(seeders);
    r.peers = Some(peers);
    r
}

#[test]
fn quality_ranks_first_then_revision_then_score() {
    let f = Fixture::new();
    let proper = "The.Movie.2020.1080p.WEB-DL.PROPER.H.264-GRP";
    let hdr = "The.Movie.2020.1080p.WEB-DL.HDR.H.265-GRP";
    let releases = [
        usenet(WEB720),
        usenet(WEB),
        usenet(proper),
        usenet(hdr),
        usenet(BLURAY),
    ];
    // Blu-ray is the best quality. Among WEB 1080p: the proper beats the first
    // release, and the score only separates releases of the same revision.
    assert_eq!(
        ranked(&f, &releases),
        vec![BLURAY, proper, hdr, WEB, WEB720]
    );
    // With no propers preferred, the revision is no key: the score decides.
    let mut g = Fixture::new();
    g.propers = Propers::DoNotPrefer;
    assert_eq!(
        ranked(&g, &releases),
        [BLURAY, hdr, WEB, proper, WEB720].map(String::from)
    );
}

#[test]
fn refused_releases_are_left_out() {
    let f = Fixture::new();
    let releases = [
        usenet("The.Movie.2020.DVD.x264-GRP"),
        usenet(WEB),
        usenet("..."),
    ];
    assert_eq!(ranked(&f, &releases), vec![WEB]);
    assert!(ranked(&f, &[]).is_empty());
}

#[test]
fn qualities_in_one_profile_group_rank_the_same() {
    // WEB-DL and WEBRip 1080p share one step, so the score decides.
    let f = Fixture::new();
    let rip = "The.Movie.2020.1080p.WEBRip.H.264-GRP";
    let hdr_dl = "The.Movie.2020.1080p.WEB-DL.HDR.H.264-GRP";
    assert_eq!(
        ranked(&f, &[usenet(rip), usenet(hdr_dl)]),
        vec![hdr_dl, rip]
    );
    assert_eq!(
        ranked(&f, &[usenet(hdr_dl), usenet(rip)]),
        vec![hdr_dl, rip]
    );
}

#[test]
fn the_preferred_protocol_then_the_indexer_priority_break_ties() {
    let mut f = Fixture::new();
    let mut a = usenet(WEB);
    a.name = format!("{WEB}.a");
    let b = torrent(&format!("{WEB}.b"), 10, 10);
    assert_eq!(
        ranked(&f, &[a.clone(), b.clone()]),
        vec![a.name.clone(), b.name.clone()],
        "equal: input order"
    );
    f.preferred_protocol = Some(Protocol::Torrent);
    assert_eq!(
        ranked(&f, &[a.clone(), b.clone()]),
        vec![b.name.clone(), a.name.clone()]
    );

    let g = Fixture::new();
    let mut first = usenet(&format!("{WEB}.first"));
    first.indexer_priority = 1;
    let mut last = usenet(&format!("{WEB}.last"));
    last.indexer_priority = 50;
    assert_eq!(
        ranked(&g, &[last.clone(), first.clone()]),
        vec![first.name.clone(), last.name.clone()],
        "a lower number is first"
    );
}

#[test]
fn episodes_rank_a_season_pack_first_then_fewer_episodes_then_the_earlier_one() {
    let f = Fixture::new();
    let show = |tag: &str, episodes: u32| {
        let mut r = usenet(&format!("The.Show.{tag}.1080p.WEB-DL.H.264-GRP"));
        r.episode_count = episodes;
        r
    };
    let releases = [
        show("S01E05E06", 2),
        show("S01", 10),
        show("S01E07", 1),
        show("S01E03", 1),
    ];
    let names: Vec<String> = ranked(&f, &releases);
    assert_eq!(
        names,
        vec![
            "The.Show.S01.1080p.WEB-DL.H.264-GRP",
            "The.Show.S01E03.1080p.WEB-DL.H.264-GRP",
            "The.Show.S01E07.1080p.WEB-DL.H.264-GRP",
            "The.Show.S01E05E06.1080p.WEB-DL.H.264-GRP",
        ]
    );
}

#[test]
fn anime_ranks_more_episodes_first_but_a_season_pack_still_leads() {
    let mut f = Fixture::new();
    f.anime = true;
    let show = |tag: &str, episodes: u32| {
        let mut r = usenet(&format!("The.Show.{tag}.1080p.WEB-DL.H.264-GRP"));
        r.episode_count = episodes;
        r
    };
    let releases = [
        show("S01E03", 1),
        show("S01E05E06", 2),
        show("S01", 12),
        show("S01E07E08E09", 3),
    ];
    let names: Vec<String> = ranked(&f, &releases);
    assert_eq!(
        names,
        vec![
            "The.Show.S01.1080p.WEB-DL.H.264-GRP",
            "The.Show.S01E07E08E09.1080p.WEB-DL.H.264-GRP",
            "The.Show.S01E05E06.1080p.WEB-DL.H.264-GRP",
            "The.Show.S01E03.1080p.WEB-DL.H.264-GRP",
        ]
    );
}

#[test]
fn indexer_flags_rank_only_when_the_setting_is_on() {
    let mut f = Fixture::new();
    let name = |s: &str| format!("{WEB}.{s}");
    let mut plain = usenet(&name("plain"));
    plain.flags = vec![];
    let mut flagged = usenet(&name("flagged"));
    flagged.flags = vec!["freeleech".into(), "internal".into()];
    let list = [plain, flagged];
    assert_eq!(
        ranked(&f, &list),
        vec![name("plain"), name("flagged")],
        "off: input order"
    );
    f.prefer_indexer_flags = true;
    assert_eq!(ranked(&f, &list), vec![name("flagged"), name("plain")]);
    // The indexer priority still comes first.
    let mut low = usenet(&name("low"));
    low.indexer_priority = 1;
    let mut list = list.to_vec();
    list.push(low);
    assert_eq!(ranked(&f, &list)[0], name("low"));
}

#[test]
fn torrents_rank_by_rounded_log_of_seeders_then_peers() {
    let f = Fixture::new();
    let name = |s: &str| format!("{WEB}.{s}");
    let many = torrent(&name("many"), 1000, 5);
    let some = torrent(&name("some"), 100, 5);
    let few = torrent(&name("few"), 10, 5);
    let none = torrent(&name("none"), 0, 0);
    assert_eq!(
        ranked(&f, &[none.clone(), few.clone(), many.clone(), some.clone()]),
        vec![name("many"), name("some"), name("few"), name("none")]
    );
    // 90 and 110 seeders are the same bucket; the peers then decide.
    let a = torrent(&name("a"), 90, 5);
    let b = torrent(&name("b"), 110, 500);
    assert_eq!(ranked(&f, &[a, b]), vec![name("b"), name("a")]);
    // A usenet post and a torrent are not compared on seeders.
    let post = usenet(&name("post"));
    let t = torrent(&name("t"), 5000, 5000);
    assert_eq!(ranked(&f, &[post, t]), vec![name("post"), name("t")]);
}

#[test]
fn fresher_usenet_posts_rank_first() {
    let f = Fixture::new();
    let name = |s: &str| format!("{WEB}.{s}");
    let at = |s: &str, minutes: Option<u64>| {
        let mut r = usenet(&name(s));
        r.age_minutes = minutes;
        r
    };
    let releases = [
        at("year", Some(60 * 24 * 400)),
        at("week", Some(60 * 24 * 3)),
        at("unknown", None),
        at("hour", Some(10)),
        at("day", Some(600)),
        at("month", Some(60 * 24 * 30)),
    ];
    assert_eq!(
        ranked(&f, &releases),
        vec![
            name("hour"),
            name("day"),
            name("week"),
            name("month"),
            name("year"),
            name("unknown")
        ]
    );
}

#[test]
fn size_nearest_the_preferred_wins_and_without_one_the_biggest_wins() {
    let mut f = Fixture::new();
    // 100 minutes at 30 MB per minute: 3000 MB is the target.
    f.limits = vec![(
        WebDl1080p,
        SizeLimits {
            min: 0.0,
            preferred: Some(30.0),
            max: None,
        },
    )];
    let sized = |s: &str, mb: Option<u64>| {
        let mut r = usenet(&format!("{WEB}.{s}"));
        r.size_bytes = mb.map(|m| m * 1_048_576);
        r
    };
    let name = |s: &str| format!("{WEB}.{s}");
    let releases = [
        sized("far", Some(9000)),
        sized("near", Some(3050)),
        sized("unknown", None),
        sized("exact", Some(3000)),
        sized("small", Some(1000)),
    ];
    // 3000 and 3050 are inside one 200 MB step of the target; the stable sort keeps their order.
    assert_eq!(
        ranked(&f, &releases),
        vec![
            name("near"),
            name("exact"),
            name("small"),
            name("far"),
            name("unknown")
        ]
    );
    // No preferred size: the biggest wins.
    f.limits = vec![(
        WebDl1080p,
        SizeLimits {
            min: 0.0,
            preferred: None,
            max: None,
        },
    )];
    assert_eq!(
        ranked(&f, &releases),
        vec![
            name("far"),
            name("near"),
            name("exact"),
            name("small"),
            name("unknown")
        ]
    );
}

#[test]
fn a_profile_size_beats_the_global_limits_and_no_entry_falls_back() {
    let mut f = Fixture::new();
    // The global limits: 10 to 50 MB per minute, so 1000 to 5000 MB for 100 minutes.
    f.limits = vec![(
        WebDl1080p,
        SizeLimits {
            min: 10.0,
            preferred: Some(30.0),
            max: Some(50.0),
        },
    )];
    let codes = |f: &Fixture, size_bytes: u64| {
        let mut r = Release::new(WEB, Protocol::Usenet);
        r.size_bytes = Some(size_bytes);
        decide(&f.ctx(), &r)
            .rejections
            .iter()
            .map(|x| x.code)
            .collect::<Vec<_>>()
    };
    // 8 GB is 82 MB per minute: over the global maximum, inside a looser override.
    assert_eq!(codes(&f, 8 * GB), vec![RejectionCode::AboveMaximumSize]);
    f.profile.sizes = vec![QualitySize {
        quality: WebDl1080p,
        limits: SizeLimits {
            min: 10.0,
            preferred: None,
            max: Some(100.0),
        },
    }];
    assert_eq!(codes(&f, 8 * GB), Vec::<RejectionCode>::new());
    // 2 GB is 20 MB per minute: inside the global limits, below a stricter override.
    f.profile.sizes[0].limits = SizeLimits {
        min: 25.0,
        preferred: None,
        max: Some(100.0),
    };
    assert_eq!(codes(&f, 2 * GB), vec![RejectionCode::BelowMinimumSize]);
    // An override for another quality changes nothing here.
    f.profile.sizes[0].quality = WebRip1080p;
    assert_eq!(codes(&f, 2 * GB), Vec::<RejectionCode>::new());
    // The override also stands alone when the global table has no entry.
    f.limits = Vec::new();
    f.profile.sizes[0].quality = WebDl1080p;
    assert_eq!(codes(&f, 2 * GB), vec![RejectionCode::BelowMinimumSize]);
}

#[test]
fn ranking_prefers_the_size_nearest_the_preferred_size_of_the_profile() {
    let mut f = Fixture::new();
    // Globally 30 MB per minute (3000 MB for 100 minutes) is the target.
    f.limits = vec![(
        WebDl1080p,
        SizeLimits {
            min: 0.0,
            preferred: Some(30.0),
            max: None,
        },
    )];
    let sized = |s: &str, mb: u64| {
        let mut r = usenet(&format!("{WEB}.{s}"));
        r.size_bytes = Some(mb * 1_048_576);
        r
    };
    let name = |s: &str| format!("{WEB}.{s}");
    let releases = [sized("low", 3000), sized("high", 6000)];
    assert_eq!(ranked(&f, &releases), vec![name("low"), name("high")]);
    // The profile's own target is 60 MB per minute: the order turns over.
    f.profile.sizes = vec![QualitySize {
        quality: WebDl1080p,
        limits: SizeLimits {
            min: 0.0,
            preferred: Some(60.0),
            max: None,
        },
    }];
    assert_eq!(ranked(&f, &releases), vec![name("high"), name("low")]);
}

#[test]
fn ranking_is_stable_for_equal_releases() {
    let f = Fixture::new();
    let names: Vec<String> = (0..6).map(|i| format!("{WEB}.{i}")).collect();
    let releases: Vec<Release> = names.iter().map(|n| usenet(n)).collect();
    assert_eq!(ranked(&f, &releases), names);
}

// --- the whole run on a list of fake releases ------------------------------------

#[test]
fn a_list_of_fake_releases_is_decided_and_ranked() {
    let mut f = Fixture::new();
    f.terms = TermSet::new(&[profile_of("No hard subs", &[], &["hardcoded"])]);
    f.held = Some(held(WebDl720p));
    f.blocklist = vec![Blocked {
        title: "The.Movie.2020.1080p.BluRay.x264-BLOCKED".into(),
        info_hash: None,
    }];
    let list = [
        ("The.Movie.2020.1080p.WEB-DL.H.264-GRP", true),
        ("The.Movie.2020.1080p.BluRay.x264-GRP", true),
        ("The.Movie.2020.1080p.BluRay.x264-BLOCKED", false),
        ("The.Movie.2020.720p.WEB-DL.H.264-OTHER", false), // not better than the file
        ("The.Movie.2020.SDTV.XviD-GRP", false),
        ("The.Movie.2020.1080p.WEB-DL.Hardcoded.H.264-GRP", false),
        ("a1b2c3d4e5f6a7b8c9d0e1f2", false),
    ];
    let releases: Vec<Release> = list.iter().map(|(n, _)| usenet(n)).collect();
    let ctx = f.ctx();
    let decisions: Vec<Decision> = releases.iter().map(|r| decide(&ctx, r)).collect();
    for ((name, want), d) in list.iter().zip(&decisions) {
        assert_eq!(d.accepted(), *want, "{name}: {:?}", d.rejections);
    }
    let items: Vec<Decided<'_>> = releases
        .iter()
        .zip(&decisions)
        .map(|(release, decision)| Decided { release, decision })
        .collect();
    assert_eq!(rank(&ctx, &items), vec![1, 0], "Blu-ray, then WEB-DL");
}
