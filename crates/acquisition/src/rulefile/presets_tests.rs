//! The guide that is part of kownip is checked here in full: this is what
//! allows [`Patterns::trusted`], and what finds a new version of the guide
//! that kownip cannot read.

use std::collections::BTreeSet;

use super::*;
use crate::quality::{Batch, New, Store};
use moss_platform::db::dbtest;
use moss_platform::timestamp::Timestamp;

const HD_BLURAY_WEB: &str = "d1d67249d3890e49bc12e275d989a7e9";

fn id_named(kind: PresetKind, name: &str) -> String {
    let all = READ.presets();
    let found = all.iter().find(|p| p.kind == kind && p.name == name);
    found
        .unwrap_or_else(|| panic!("no preset {name}"))
        .id
        .clone()
}

/// The guide's format with this name in the part for `kind`.
fn format_id(kind: PresetKind, name: &str) -> String {
    let part = READ.parts.iter().find(|p| PresetKind::of(p.app) == kind);
    let mut all = part.unwrap().formats.iter();
    let (id, _) = all.find(|(_, f)| f.draft.name == name).unwrap();
    id.clone()
}

fn stored(id: &str, format: &CustomFormat, origin: Option<Origin>) -> StoredFormat {
    StoredFormat {
        id: id.into(),
        format: format.clone(),
        origin,
        created_at: Timestamp(0),
        updated_at: Timestamp(0),
    }
}

fn here(formats: Vec<StoredFormat>) -> Here {
    Here {
        formats,
        ..Here::default()
    }
}

/// What the page sends to store all of `reading`: a format that is here is
/// used as it is, and a name that is taken gets a free one.
fn all_of(reading: &PresetReading, next: &mut u32) -> Batch {
    let mut id = || {
        *next += 1;
        format!("n{next}")
    };
    let mut batch = Batch::default();
    let mut ids: HashMap<String, String> = HashMap::new();
    for draft in &reading.reading.formats {
        if matches!(draft.state, FormatState::New | FormatState::Clash) {
            let mut item = draft.format.clone().unwrap();
            if let Some(free) = &draft.free_name {
                item.name.clone_from(free);
            }
            let new = New {
                id: id(),
                item,
                origin: READ.format_origin(draft.guide_id.as_ref().unwrap()),
            };
            ids.insert(draft.key.clone(), new.id.clone());
            batch.formats.push(new);
        } else {
            ids.insert(draft.key.clone(), draft.existing_id.clone().unwrap());
        }
    }
    let draft = &reading.reading.profiles[0];
    let mut item = draft.profile.clone().unwrap();
    for score in &mut item.scores {
        score.format.clone_from(&ids[&score.format]);
    }
    let origin = READ.profile_origin(draft.guide_id.as_ref().unwrap(), &item);
    batch.profiles.push(New {
        id: id(),
        item,
        origin,
    });
    batch
}

async fn now_here(store: &Store) -> Here {
    Here {
        formats: store.list_formats().await.unwrap(),
        profile_names: store
            .list_profiles()
            .await
            .unwrap()
            .into_iter()
            .map(|p| p.profile.name)
            .collect(),
        ..Here::default()
    }
}

#[test]
fn every_format_of_the_guide_is_read_and_its_patterns_build() {
    let all: Value = serde_json::from_str(GUIDE).unwrap();
    for app in [App::Sonarr, App::Radarr] {
        // Not trusted: each pattern is built.
        let mut patterns = Patterns::default();
        let mut count = 0;
        for raw in values(&all[app.key()], "formats") {
            let draft = formats::translate(raw, app, &mut patterns);
            let notes: Vec<_> = draft
                .notes
                .iter()
                .filter(|n| n.condition.is_some())
                .collect();
            assert!(notes.is_empty(), "{}: {notes:?}", draft.name);
            let format = draft
                .format
                .unwrap_or_else(|| panic!("{} is left out", draft.name));
            assert_eq!(format.validate(), Ok(()), "{}", draft.name);
            assert!(!draft.choice, "{} needs a choice", draft.name);
            count += 1;
        }
        assert!(count > 200, "{count}");
    }
}

#[test]
fn no_two_formats_or_profiles_of_the_guide_share_a_name() {
    let mut names: HashMap<String, &str> = HashMap::new();
    let (mut twins, mut endings) = (0, 0);
    for part in &READ.parts {
        for (id, format) in &part.formats {
            assert_eq!(id.len(), 32, "{id}");
            let name = name_key(&format.draft.name);
            endings += usize::from(name.ends_with(" (movies)") || name.ends_with(" (series)"));
            match names.insert(name, id) {
                None => {}
                Some(other) => {
                    assert_eq!(format.twin.as_deref(), Some(other), "{}", format.draft.name);
                    twins += 1;
                    let twin = READ.format(other).unwrap();
                    assert_eq!(twin.version, format.version, "{}", format.draft.name);
                    assert_eq!(twin.draft.name, format.draft.name);
                }
            }
        }
    }
    assert!(twins > 100, "{twins}");
    assert!(endings > 50, "{endings}");
    let mut names: BTreeSet<String> = BTreeSet::new();
    for profile in READ.parts.iter().flat_map(|p| p.profiles.values()) {
        assert!(names.insert(name_key(&profile.name)), "{}", profile.name);
    }
}

#[test]
fn every_preset_is_one_whole_profile() {
    assert_eq!(READ.presets().len(), 60);
    for preset in READ.presets() {
        let reading = READ.preset(&preset.id, &Here::default()).unwrap();
        let name = &preset.name;
        assert_eq!(reading.kind, preset.kind);
        assert!(!preset.qualities.is_empty(), "{name}");
        let [draft] = &reading.reading.profiles[..] else {
            panic!("{name} has {} profiles", reading.reading.profiles.len());
        };
        assert!(draft.notes.is_empty(), "{name}: {:?}", draft.notes);
        assert_eq!(draft.guide_id.as_deref(), Some(preset.id.as_str()));
        let profile = draft.profile.as_ref().unwrap();
        assert_eq!(profile.validate(), Ok(()), "{name}");
        assert!(!profile.sizes.is_empty(), "{name}");

        // Every format has its one score.
        let keys: Vec<&str> = reading
            .reading
            .formats
            .iter()
            .map(|f| f.key.as_str())
            .collect();
        let scored: Vec<&str> = profile.scores.iter().map(|s| s.format.as_str()).collect();
        assert_eq!(keys, scored, "{name}");
        assert!(profile.scores.iter().all(|s| s.score != 0), "{name}");
        for format in &reading.reading.formats {
            assert_eq!(format.state, FormatState::New, "{name}: {}", format.name);
            assert!(format.format.is_some(), "{name}: {}", format.name);
        }

        // No format is in two groups, and a group picks from its own.
        let mut seen: HashSet<&str> = HashSet::new();
        for group in &reading.groups {
            assert!(!group.formats.is_empty(), "{name}: {}", group.name);
            assert!(group.picked.iter().all(|k| group.formats.contains(k)));
            assert!(!group.description.contains('<'), "{}", group.description);
            for key in &group.formats {
                assert!(keys.contains(&key.as_str()), "{name}: {key}");
                assert!(seen.insert(key), "{name}: {key} is in two groups");
            }
        }
        for set in &reading.exclusive {
            assert!(set.len() > 1 && set.iter().all(|k| keys.contains(&k.as_str())));
        }
    }
    assert!(READ.preset("no such preset", &Here::default()).is_none());
}

#[test]
fn a_preset_holds_what_the_guide_says() {
    let reading = READ.preset(HD_BLURAY_WEB, &Here::default()).unwrap();
    assert_eq!(reading.kind, PresetKind::Movies);
    assert_eq!(reading.source.commit.len(), 40);
    assert_eq!(reading.reading.formats.len(), 71);
    assert_eq!(reading.groups.len(), 9);
    let left_out: usize = reading.groups.iter().map(|g| g.unscored).sum();
    assert_eq!((left_out, reading.unscored), (32, 0));
    let grouped: HashSet<&String> = reading.groups.iter().flat_map(|g| &g.formats).collect();
    let own: Vec<_> = reading
        .reading
        .formats
        .iter()
        .filter(|f| !grouped.contains(&f.key))
        .collect();
    let picked: usize = reading
        .groups
        .iter()
        .filter(|g| g.default)
        .map(|g| g.picked.len())
        .sum();
    assert_eq!(own.len() + picked, 27);
    // Radarr says the language in the profile, kownip with a score.
    assert_eq!(own[0].name, "Language: Not Original");
    let profile = reading.reading.profiles[0].profile.as_ref().unwrap();
    assert_eq!(profile.scores[0].score, -10_000);
    assert_eq!(profile.name, "HD Bluray + WEB");
    let preset = &READ.presets().iter().find(|p| p.id == HD_BLURAY_WEB);
    assert_eq!(
        preset.unwrap().qualities,
        ["Bluray-1080p", "WEB 1080p", "Bluray-720p"]
    );
    // The top of Radarr's slider is no limit.
    let size = profile
        .sizes
        .iter()
        .find(|s| s.quality == moss_release::Quality::WebDl1080p)
        .unwrap();
    assert_eq!(size.limits.min, 12.5);
    assert_eq!((size.limits.preferred, size.limits.max), (None, None));
    // Two ways to treat x265, of which one is used.
    let names: Vec<Vec<&str>> = reading
        .exclusive
        .iter()
        .map(|set| {
            set.iter()
                .map(|key| {
                    let all = &reading.reading.formats;
                    all.iter().find(|f| &f.key == key).unwrap().name.as_str()
                })
                .collect()
        })
        .collect();
    assert!(
        names
            .iter()
            .any(|set| set.iter().all(|n| n.starts_with("x265"))),
        "{names:?}"
    );
}

#[test]
fn a_profile_for_any_language_gets_no_language_format() {
    let id = id_named(PresetKind::Movies, "[German] HD Bluray + WEB");
    let reading = READ.preset(&id, &Here::default()).unwrap();
    let grouped: HashSet<&String> = reading.groups.iter().flat_map(|g| &g.formats).collect();
    let mut own = reading
        .reading
        .formats
        .iter()
        .filter(|f| !grouped.contains(&f.key));
    assert!(own.all(|f| f.name != "Language: Not Original"));

    let id = id_named(PresetKind::Movies, "[French MULTi.VF] HD Bluray + WEB");
    let reading = READ.preset(&id, &Here::default()).unwrap();
    assert_eq!(reading.reading.formats[0].name, "Language: Not French");
}

/// The whole guide is in one store: each preset added in full, and then a
/// second time.
#[tokio::test]
async fn every_preset_can_be_added_and_a_second_time_adds_no_format() {
    let db = dbtest::open_test_db().await;
    let store = Store::new(db.db().clone());
    // A person's own format under a name of the guide.
    let own: CustomFormat = serde_json::from_value(serde_json::json!({
        "name": "Repack/Proper",
        "conditions": [{"type": "title", "pattern": "mine"}],
    }))
    .unwrap();
    store
        .create_format("own", &own, Timestamp(1))
        .await
        .unwrap();

    let mut next = 0;
    for preset in READ.presets() {
        let here = now_here(&store).await;
        let reading = READ.preset(&preset.id, &here).unwrap();
        for format in &reading.reading.formats {
            let clash = format.state == FormatState::Clash;
            assert_eq!(
                clash,
                format.name == "Repack/Proper" && format.free_name.is_some()
            );
            assert!(!matches!(
                format.state,
                FormatState::Changed | FormatState::Older
            ));
        }
        store
            .import_rules(&all_of(&reading, &mut next), Timestamp(2))
            .await
            .unwrap_or_else(|e| panic!("{}: {:?} {}", preset.name, e.name, e.error));
    }
    let first = now_here(&store).await;
    assert_eq!(first.profile_names.len(), 60);
    for preset in READ.presets() {
        let reading = READ.preset(&preset.id, &first).unwrap();
        let batch = all_of(&reading, &mut next);
        assert!(batch.formats.is_empty(), "{}", preset.name);
        // The profile itself is new each time, under a free name.
        assert!(
            batch.profiles[0].item.name.ends_with(" (2)"),
            "{}",
            preset.name
        );
    }
    assert_eq!(store.get_format("own").await.unwrap().format, own);

    // Nothing says that it was changed or is old.
    for format in &first.formats {
        let view = READ.origin_of_format(format);
        assert_eq!(view.is_none(), format.id == "own", "{}", format.format.name);
        if let Some(view) = view {
            assert!(!view.changed && !view.newer, "{}", format.format.name);
            assert_eq!(view.commit, READ.source().commit);
        }
    }
    for profile in store.list_profiles().await.unwrap() {
        let view = READ.origin_of_profile(&profile).unwrap();
        assert!(!view.changed && !view.newer, "{}", profile.profile.name);
    }
}

#[test]
fn a_format_from_the_guide_is_known_again_by_its_origin() {
    let id = format_id(PresetKind::Movies, "Repack/Proper");
    let guide = READ.format(&id).unwrap().draft.format.clone().unwrap();
    let origin = READ.format_origin(&id);
    let state = |formats: Vec<StoredFormat>| {
        let reading = READ.preset(HD_BLURAY_WEB, &here(formats)).unwrap();
        let all = &reading.reading.formats;
        let found = all
            .iter()
            .find(|f| f.guide_id.as_ref() == Some(&id))
            .unwrap();
        (
            found.state,
            found.existing_id.clone(),
            found.free_name.clone(),
        )
    };
    let f1 = Some("f1".to_string());

    // Under another name it is still the same.
    let renamed = CustomFormat {
        name: "Second try".into(),
        ..guide.clone()
    };
    let same = stored("f1", &renamed, origin.clone());
    assert_eq!(
        state(vec![same.clone()]),
        (FormatState::Same, f1.clone(), None)
    );
    let view = READ.origin_of_format(&same).unwrap();
    assert!(!view.changed && !view.newer);

    // Changed here.
    let mut edited = renamed.clone();
    edited.conditions.pop();
    let changed = stored("f1", &edited, origin.clone());
    assert_eq!(
        state(vec![changed.clone()]),
        (FormatState::Changed, f1.clone(), None)
    );
    assert!(READ.origin_of_format(&changed).unwrap().changed);

    // From an older version of the guide, and not changed since.
    let mut old = origin.clone().unwrap();
    old.version = format_version(&edited);
    let older = stored("f1", &edited, Some(old));
    assert_eq!(
        state(vec![older.clone()]),
        (FormatState::Older, f1.clone(), None)
    );
    let view = READ.origin_of_format(&older).unwrap();
    assert!(!view.changed && view.newer);

    // A format that only has the name.
    let own = CustomFormat {
        name: "repack/PROPER".into(),
        ..edited
    };
    assert_eq!(
        state(vec![stored("f1", &own, None)]),
        (
            FormatState::Clash,
            f1.clone(),
            Some("Repack/Proper (2)".into())
        )
    );
    // One that a person imported from a file of the guide.
    assert_eq!(
        state(vec![stored("f1", &guide, None)]),
        (FormatState::Same, f1, None)
    );
}

#[test]
fn a_format_of_both_parts_is_known_from_either() {
    let (id, format) = READ.parts[1]
        .formats
        .iter()
        .find(|(_, f)| f.twin.is_some() && f.draft.name == "Repack/Proper")
        .unwrap();
    let mut edited = format.draft.format.clone().unwrap();
    edited.conditions.pop();
    let from_series = stored("f1", &edited, READ.format_origin(id));
    let reading = READ
        .preset(HD_BLURAY_WEB, &here(vec![from_series]))
        .unwrap();
    let found = reading
        .reading
        .formats
        .iter()
        .find(|f| f.name == "Repack/Proper");
    assert_eq!(found.unwrap().state, FormatState::Changed);
}

#[test]
fn a_profile_is_changed_by_what_it_does_and_not_by_its_name() {
    let reading = READ.preset(HD_BLURAY_WEB, &Here::default()).unwrap();
    let mut profile = reading.reading.profiles[0].profile.clone().unwrap();
    // A person left most formats out: that is not a change.
    profile.scores.truncate(3);
    let origin = READ.profile_origin(HD_BLURAY_WEB, &profile);
    let view = |profile: &Profile, origin: &Option<Origin>| {
        READ.origin_of_profile(&StoredProfile {
            id: "p".into(),
            profile: profile.clone(),
            origin: origin.clone(),
            created_at: Timestamp(0),
            updated_at: Timestamp(0),
        })
        .unwrap()
    };
    let mut renamed = profile.clone();
    renamed.name = "Movies".into();
    renamed.scores.reverse();
    renamed.scores.push(FormatScore {
        format: "other".into(),
        score: 0,
    });
    assert!(!view(&renamed, &origin).changed);
    let mut other = profile.clone();
    other.scores[1].score += 1;
    assert!(view(&other, &origin).changed);
    let mut old = origin.clone().unwrap();
    old.version = "an older one".into();
    let view = view(&profile, &Some(old));
    assert!(view.newer && !view.changed);
    // It is what the database keeps.
    let json = origin.as_ref().map(Origin::to_json);
    assert_eq!(Origin::read(json.as_deref()).unwrap(), origin);
    assert!(READ.profile_origin("nothing", &profile).is_none());
    assert!(READ.format_origin("nothing").is_none());
}

#[test]
fn the_text_of_a_group_is_plain() {
    let text = |html: &str| plain_text(Some(&Value::from(html)));
    assert_eq!(text("One<br>two<BR />three"), "One\ntwo\nthree");
    assert_eq!(text("<b>Only</b> &lt;one&gt; &amp;lt;"), "Only <one> &lt;");
    assert_eq!(text("cut <a href=\"x\""), "cut");
    assert_eq!(plain_text(None), "");
}
