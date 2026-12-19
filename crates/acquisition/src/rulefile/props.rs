//! Property tests: what kownip exports, kownip reads back as the same thing;
//! and no text makes the reader panic.

use std::collections::BTreeMap;

use proptest::prelude::*;
use serde_json::{json, Value};

use super::*;
use moss_platform::timestamp::Timestamp;
use moss_release::{FormatScore, FormatScores, Item, QualitySize};

/// Numbers with one decimal, as people write them.
fn tenths(range: std::ops::Range<u32>) -> impl Strategy<Value = f64> {
    range.prop_map(|v| f64::from(v) / 10.0)
}

fn condition() -> impl Strategy<Value = Value> {
    let kind = prop_oneof![
        "[a-z]{1,8}".prop_map(|p| json!({"type": "title", "pattern": p})),
        "[a-z]{1,8}".prop_map(|p| json!({"type": "group", "pattern": p})),
        prop::sample::select(moss_release::LANGUAGES.to_vec())
            .prop_map(|l| json!({"type": "language", "value": l})),
        prop::sample::select(moss_release::Source::ALL.to_vec())
            .prop_map(|s| json!({"type": "source", "value": s.key()})),
        prop::sample::select(moss_release::Modifier::ALL.to_vec())
            .prop_map(|m| json!({"type": "modifier", "value": m.key()})),
        (1..4000u16).prop_map(|r| json!({"type": "resolution", "value": r})),
        (tenths(0..500), tenths(500..1000))
            .prop_map(|(a, b)| json!({"type": "size", "min_gb": a, "max_gb": b})),
        (1900..2000u16).prop_map(|y| json!({"type": "year", "min": y})),
    ];
    (kind, "[A-Za-z ]{0,10}", any::<bool>(), any::<bool>()).prop_map(
        |(mut kind, name, negate, required)| {
            kind["name"] = json!(name);
            kind["negate"] = json!(negate);
            kind["required"] = json!(required);
            kind
        },
    )
}

/// Formats the store takes, with names that differ.
fn formats() -> impl Strategy<Value = Vec<StoredFormat>> {
    let body = (prop::collection::vec(condition(), 1..6), any::<bool>());
    prop::collection::btree_map("[a-zé ()\"]{0,6}[a-z]", body, 0..5).prop_map(|map| {
        let keys: BTreeMap<String, _> = map
            .into_iter()
            .map(|(name, body)| (name_key(&name), body))
            .collect();
        keys.into_iter()
            .enumerate()
            .map(|(i, (name, (conditions, include)))| StoredFormat {
                id: format!("id{i}"),
                format: serde_json::from_value(json!({
                    "name": name,
                    "conditions": conditions,
                    "include_in_name": include,
                }))
                .unwrap(),
                origin: None,
                created_at: Timestamp(0),
                updated_at: Timestamp(0),
            })
            .inspect(|stored| stored.format.validate().unwrap())
            .collect()
    })
}

fn limits() -> impl Strategy<Value = SizeLimits> {
    (
        tenths(0..100),
        prop::option::of(tenths(100..200)),
        prop::option::of(tenths(200..900)),
    )
        .prop_map(|(min, preferred, max)| SizeLimits {
            min,
            preferred,
            max,
        })
}

/// A profile that scores some of the formats `id0` to `id4`.
fn profile() -> impl Strategy<Value = Profile> {
    (
        Just(Quality::all().collect::<Vec<_>>()).prop_shuffle(),
        prop::collection::vec((1..4usize, any::<bool>(), limits()), 2..12),
        any::<prop::sample::Index>(),
        any::<bool>(),
        (-50..50i32, 50..500i32, 1..50i32),
        prop::collection::btree_map(0..5usize, -100..100i32, 0..5),
    )
        .prop_map(|(order, groups, cutoff, upgrade_allowed, scores, scored)| {
            let mut left = order.into_iter();
            let mut items = Vec::new();
            let mut sizes = Vec::new();
            for (i, (count, allowed, limits)) in groups.into_iter().enumerate() {
                let qualities: Vec<Quality> = left.by_ref().take(count).collect();
                let Some(first) = qualities.first() else {
                    break;
                };
                sizes.push(QualitySize {
                    quality: *first,
                    limits,
                });
                items.push(Item {
                    name: (qualities.len() > 1).then(|| format!("Group {i}")),
                    qualities,
                    allowed,
                });
            }
            let cutoff = cutoff.index(items.len());
            items[cutoff].allowed = true;
            Profile {
                name: "P".into(),
                items,
                cutoff,
                upgrade_allowed,
                formats: FormatScores {
                    min: scores.0,
                    cutoff: scores.1,
                    min_upgrade: scores.2,
                },
                scores: scored
                    .into_iter()
                    .map(|(i, score)| FormatScore {
                        format: format!("id{i}"),
                        score,
                    })
                    .collect(),
                sizes,
            }
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// The formats of a file are new on an empty server, and the same on the
    /// server that wrote it.
    #[test]
    fn prop_formats_come_back_the_same(stored in formats()) {
        let text = export_formats(&stored).to_string();
        let empty = Here::default();
        if stored.is_empty() {
            prop_assert_eq!(
                read(FileKind::CustomFormats, &text, None, &empty),
                Err(ReadError::Empty)
            );
            return Ok(());
        }
        let reading = read(FileKind::CustomFormats, &text, None, &empty).unwrap();
        prop_assert_eq!(reading.formats.len(), stored.len());
        for (draft, was) in reading.formats.iter().zip(&stored) {
            prop_assert_eq!(draft.state, FormatState::New);
            prop_assert_eq!(draft.format.as_ref(), Some(&was.format));
            prop_assert!(draft.notes.is_empty());
        }
        let here = Here { formats: stored.clone(), ..Here::default() };
        let reading = read(FileKind::CustomFormats, &text, None, &here).unwrap();
        for (draft, was) in reading.formats.iter().zip(&stored) {
            prop_assert_eq!(draft.state, FormatState::Same);
            prop_assert_eq!(draft.existing_id.as_ref(), Some(&was.id));
        }
    }

    /// A profile comes back with the same steps, sizes and scores, each score
    /// on the format it was on.
    #[test]
    fn prop_profiles_come_back_the_same(stored in formats(), mut was in profile()) {
        was.scores.retain(|s| stored.iter().any(|f| f.id == s.format));
        prop_assert!(was.validate().is_ok());
        let file = export_profiles(
            &[StoredProfile {
                id: "p".into(),
                profile: was.clone(),
                origin: None,
                created_at: Timestamp(0),
                updated_at: Timestamp(0),
            }],
            &stored,
        );
        let text = file.to_string();
        let reading = read(FileKind::QualityProfiles, &text, None, &Here::default()).unwrap();
        // It carries the formats it scores, and no others.
        prop_assert_eq!(reading.formats.len(), was.scores.len());
        let draft = &reading.profiles[0];
        prop_assert!(draft.notes.is_empty(), "{:?}", draft.notes);
        let mut got = draft.profile.clone().unwrap();
        for score in &mut got.scores {
            let format = reading.formats.iter().find(|f| f.key == score.format).unwrap();
            let here = stored.iter().find(|s| Some(&s.format) == format.format.as_ref());
            score.format = here.unwrap().id.clone();
        }
        prop_assert_eq!(got, was);
    }

    /// The whole table comes back: on a server with other values every entry
    /// shows the values of the file, and on the same server nothing changes.
    #[test]
    fn prop_quality_definitions_come_back_the_same(
        sizes in prop::collection::vec((0..30usize, limits()), 0..8),
        titles in prop::collection::vec((0..30usize, "[a-zA-Z0-9-]{1,12}"), 0..8),
    ) {
        let all: Vec<Quality> = Quality::all().collect();
        let here = Here {
            limits: sizes.into_iter().map(|(i, l)| (all[i], l)).collect(),
            titles: titles.into_iter().map(|(i, t)| (all[i], t)).collect(),
            ..Here::default()
        };
        let text = export_qualities(&here).to_string();
        let same = read(FileKind::QualityDefinitions, &text, None, &here).unwrap();
        prop_assert!(same.qualities.iter().all(|q| !q.changed));
        let other = read(FileKind::QualityDefinitions, &text, None, &Here::default()).unwrap();
        prop_assert!(other.notes.is_empty());
        prop_assert_eq!(other.qualities.len(), all.len());
        for draft in other.qualities {
            prop_assert_eq!(draft.limits, Some(here.limits_of(draft.quality)));
            prop_assert_eq!(draft.title, Some(here.title_of(draft.quality)));
        }
    }

    /// A file of an app never panics, whatever its values are, and a format
    /// that is offered can always be stored.
    #[test]
    fn prop_any_app_format_is_read_without_a_panic(
        specs in prop::collection::vec(
            (
                prop::sample::select(vec![
                    "ReleaseTitleSpecification", "ReleaseGroupSpecification",
                    "EditionSpecification", "ResolutionSpecification", "SizeSpecification",
                    "YearSpecification", "SourceSpecification", "QualityModifierSpecification",
                    "LanguageSpecification", "IndexerFlagSpecification",
                    "ReleaseTypeSpecification", "Other",
                ]),
                prop_oneof![
                    (-3..70i64).prop_map(|v| json!(v)),
                    any::<i64>().prop_map(|v| json!(v)),
                    any::<f64>().prop_map(|v| json!(v)),
                    ".{0,12}".prop_map(|v| json!(v)),
                    Just(json!(null)),
                    Just(json!([1])),
                ],
                any::<bool>(),
                any::<bool>(),
                any::<bool>(),
            ),
            0..6,
        ),
        app in prop::option::of(prop_oneof![Just(App::Sonarr), Just(App::Radarr)]),
    ) {
        let specs: Vec<Value> = specs
            .into_iter()
            .map(|(implementation, value, negate, required, object)| json!({
                "name": "c",
                "implementation": implementation,
                "negate": negate,
                "required": required,
                "fields": if object {
                    json!({"value": value, "min": value, "max": value})
                } else {
                    json!([{"name": "value", "value": value}, {"name": "min", "value": value}])
                },
            }))
            .collect();
        let text = json!({"name": "F", "specifications": specs}).to_string();
        if let Ok(reading) = read(FileKind::CustomFormats, &text, app, &Here::default()) {
            for draft in reading.formats {
                prop_assert_eq!(draft.format.is_none(), draft.state == FormatState::LeftOut);
                prop_assert!(draft.format.is_some() || !draft.notes.is_empty());
                if let Some(format) = draft.format {
                    prop_assert!(format.validate().is_ok());
                }
            }
        }
    }

    /// Any text gets an answer.
    #[test]
    fn prop_any_text_is_read_without_a_panic(
        text in prop_oneof![
            ".{0,40}",
            Just("[".repeat(5000)),
            r#"\{"(items|specifications|qualities|conditions|kownip|cutoff)":(\[\{\}\]|\[1\]|"a"|1)(,"version":1)?\}"#,
        ],
    ) {
        for kind in FileKind::ALL {
            let _ = read(kind, &text, None, &Here::default());
        }
    }
}
