//! The translation of Sonarr and Radarr JSON, the refusals, and how a file
//! compares with this server. The JSON here is written for these tests.

use serde_json::{json, Value};

use super::starr::{self, Cell};
use super::*;
use moss_platform::timestamp::Timestamp;

fn spec(implementation: &str, value: Value) -> Value {
    json!({
        "name": "c",
        "implementation": implementation,
        "negate": false,
        "required": false,
        "fields": {"value": value},
    })
}

fn source(value: i64) -> Value {
    spec("SourceSpecification", json!(value))
}

fn modifier(value: i64) -> Value {
    spec("QualityModifierSpecification", json!(value))
}

fn title(pattern: &str) -> Value {
    spec("ReleaseTitleSpecification", json!(pattern))
}

fn with(mut spec: Value, negate: bool, required: bool) -> Value {
    spec["negate"] = json!(negate);
    spec["required"] = json!(required);
    spec
}

fn starr_format(name: &str, specs: Vec<Value>) -> Value {
    json!({
        "name": name,
        "includeCustomFormatWhenRenaming": false,
        "specifications": specs,
    })
}

fn read_formats(value: &Value, app: Option<App>) -> Result<Reading, ReadError> {
    read(
        FileKind::CustomFormats,
        &value.to_string(),
        app,
        &Here::default(),
    )
}

/// The one format of a file from `app`.
fn one(app: App, specs: Vec<Value>) -> FormatDraft {
    let reading = read_formats(&starr_format("F", specs), Some(app)).unwrap();
    assert_eq!(reading.formats.len(), 1);
    reading.formats.into_iter().next().unwrap()
}

/// The conditions of a format as `type value`, with `!` for negate and `*`
/// for required.
fn conditions(draft: &FormatDraft) -> Vec<String> {
    let format = draft.format.as_ref().unwrap_or_else(|| panic!("{draft:?}"));
    format
        .conditions
        .iter()
        .map(|c| {
            let json = serde_json::to_value(&c.kind).unwrap();
            let value = json.get("value").or_else(|| json.get("pattern"));
            let value = match value {
                Some(Value::String(s)) => s.clone(),
                Some(other) => other.to_string(),
                None => json.to_string(),
            };
            format!(
                "{}{}{} {value}",
                if c.negate { "!" } else { "" },
                if c.required { "*" } else { "" },
                c.kind.name()
            )
        })
        .collect()
}

fn codes(notes: &[Note]) -> Vec<NoteCode> {
    notes.iter().map(|n| n.code).collect()
}

fn stored(id: &str, value: Value) -> StoredFormat {
    StoredFormat {
        id: id.into(),
        format: serde_json::from_value(value).unwrap(),
        origin: None,
        created_at: Timestamp(0),
        updated_at: Timestamp(0),
    }
}

// --- one row of the mapping each -------------------------------------------------

#[test]
fn each_kind_of_condition_has_its_kownip_form() {
    let rows = [
        (App::Sonarr, title("x265"), "title x265"),
        (
            App::Sonarr,
            spec("ReleaseGroupSpecification", json!("^GRP$")),
            "group ^GRP$",
        ),
        (
            App::Radarr,
            spec("EditionSpecification", json!("imax")),
            "edition imax",
        ),
        (
            App::Radarr,
            spec("ResolutionSpecification", json!(2160)),
            "resolution 2160",
        ),
        (
            App::Sonarr,
            spec("LanguageSpecification", json!(2)),
            "language French",
        ),
        (
            App::Sonarr,
            spec("LanguageSpecification", json!(27)),
            "language Hindi",
        ),
        (
            App::Radarr,
            spec("LanguageSpecification", json!(26)),
            "language Hindi",
        ),
        (
            App::Sonarr,
            spec("IndexerFlagSpecification", json!(8)),
            "indexer_flag internal",
        ),
        (
            App::Radarr,
            spec("IndexerFlagSpecification", json!(32)),
            "indexer_flag internal",
        ),
        (
            App::Sonarr,
            spec("ReleaseTypeSpecification", json!(1)),
            "release_type single_episode",
        ),
        (
            App::Sonarr,
            spec("ReleaseTypeSpecification", json!(2)),
            "release_type multi_episode",
        ),
        (
            App::Sonarr,
            spec("ReleaseTypeSpecification", json!(3)),
            "release_type season_pack",
        ),
    ];
    for (app, spec, want) in rows {
        let draft = one(app, vec![spec.clone()]);
        assert_eq!(conditions(&draft), [want], "{spec}");
        assert_eq!(draft.state, FormatState::New);
        assert!(draft.notes.is_empty(), "{:?}", draft.notes);
        assert!(!draft.needs_choice);
    }
}

#[test]
fn each_source_and_modifier_has_its_kownip_form() {
    let sonarr = [
        (0, vec!["source unknown"]),
        (1, vec!["source sdtv", "source hdtv"]),
        (2, vec!["modifier raw-hd"]),
        (3, vec!["source web-dl"]),
        (4, vec!["source webrip"]),
        (5, vec!["source dvd"]),
        (7, vec!["modifier remux"]),
    ];
    for (value, want) in sonarr {
        let draft = one(App::Sonarr, vec![source(value)]);
        assert!(!draft.needs_choice, "{draft:?}");
        if value == 1 {
            // Raw HD television is a source of its own in Sonarr.
            assert_eq!(
                conditions(&draft),
                ["source sdtv", "source hdtv", "modifier none"]
            );
        } else {
            assert_eq!(conditions(&draft), want, "Sonarr source {value}");
        }
    }
    let radarr = [
        (1, "source cam"),
        (2, "source telesync"),
        (3, "source telecine"),
        (4, "source workprint"),
        (5, "source dvd"),
        (7, "source web-dl"),
        (8, "source webrip"),
        (9, "source bluray"),
    ];
    for (value, want) in radarr {
        let draft = one(App::Radarr, vec![source(value)]);
        assert_eq!(conditions(&draft), [want], "Radarr source {value}");
        assert!(draft.notes.is_empty(), "{:?}", draft.notes);
    }
    let draft = one(App::Radarr, vec![source(6)]);
    assert_eq!(conditions(&draft), ["source sdtv", "source hdtv"]);
    let modifiers = [
        (0, "modifier none"),
        (1, "source regional"),
        (2, "source screener"),
        (3, "modifier raw-hd"),
        (4, "modifier br-disk"),
        (5, "modifier remux"),
    ];
    for (value, want) in modifiers {
        let draft = one(App::Radarr, vec![modifier(value)]);
        assert_eq!(conditions(&draft), [want], "Radarr modifier {value}");
        assert!(!draft.needs_choice);
    }
}

#[test]
fn size_and_year_keep_their_bounds() {
    let mut size = spec("SizeSpecification", json!(null));
    size["fields"] = json!({"min": 1.5, "max": 20});
    let mut year = spec("YearSpecification", json!(null));
    year["fields"] = json!({"min": 1990, "max": 1999});
    let draft = one(App::Radarr, vec![size, year]);
    let format = draft.format.unwrap();
    assert_eq!(
        serde_json::to_value(&format.conditions[0].kind).unwrap(),
        json!({"type": "size", "min_gb": 1.5, "max_gb": 20.0})
    );
    assert_eq!(
        serde_json::to_value(&format.conditions[1].kind).unwrap(),
        json!({"type": "year", "min": 1990, "max": 1999})
    );
}

#[test]
fn a_name_negate_required_and_the_rename_switch_are_kept() {
    let mut first = with(title("a"), true, true);
    first["name"] = json!("Not A");
    let mut value = starr_format("  My format ", vec![first, title("b")]);
    value["includeCustomFormatWhenRenaming"] = json!(true);
    let reading = read_formats(&value, None).unwrap();
    let format = reading.formats[0].format.as_ref().unwrap();
    assert_eq!(format.name, "My format");
    assert!(format.include_in_name);
    assert_eq!(format.conditions[0].name, "Not A");
    assert_eq!(conditions(&reading.formats[0]), ["!*title a", "title b"]);
}

#[test]
fn the_fields_can_be_an_object_or_the_list_of_the_api() {
    let guide = json!({
        "trash_id": "0123",
        "trash_scores": {"default": 5},
        "name": "F",
        "includeCustomFormatWhenRenaming": false,
        "specifications": [{
            "name": "c",
            "implementation": "LanguageSpecification",
            "negate": false,
            "required": true,
            "fields": {"value": 2, "exceptLanguage": false},
        }],
    });
    let api = json!([{
        "id": 7,
        "name": "F",
        "includeCustomFormatWhenRenaming": false,
        "specifications": [{
            "name": "c",
            "implementation": "LanguageSpecification",
            "implementationName": "Language",
            "infoLink": "https://wiki.example/sonarr/settings",
            "negate": false,
            "required": true,
            "fields": [
                {"order": 0, "name": "value", "label": "Language", "value": 2, "type": "select",
                 "advanced": false, "selectOptions": [{"value": 2, "name": "French", "order": 2}]},
                {"order": 1, "name": "exceptLanguage", "label": "Except", "value": false, "type": "checkbox"},
            ],
        }],
    }]);
    let guide = read_formats(&guide, None).unwrap();
    let api = read_formats(&api, None).unwrap();
    assert_eq!(conditions(&guide.formats[0]), ["*language French"]);
    assert_eq!(guide.formats, api.formats);
    // The link says which app; the same number means the same in both.
    assert_eq!((guide.app, api.app), (None, Some(App::Sonarr)));
}

// --- the same meaning ---------------------------------------------------------------

#[test]
fn a_negated_television_is_two_negated_required_conditions() {
    let draft = one(App::Radarr, vec![with(source(6), true, false)]);
    assert_eq!(conditions(&draft), ["!*source sdtv", "!*source hdtv"]);
    assert!(!draft.needs_choice);
}

#[test]
fn a_required_television_still_matches() {
    let draft = one(App::Radarr, vec![with(source(6), false, true)]);
    assert_eq!(conditions(&draft), ["source sdtv", "source hdtv"]);
}

#[test]
fn a_changed_type_beside_another_needs_a_choice() {
    // Regional OR remux, both modifiers in Radarr. In kownip one of them is a
    // source, and two types mean "and".
    let draft = one(App::Radarr, vec![modifier(1), modifier(5)]);
    assert!(draft.needs_choice);
    assert_eq!(
        draft.source,
        ["Quality modifier is Regional", "Quality modifier is Remux"]
    );
    assert_eq!(codes(&draft.notes), [NoteCode::Approximate]);
    assert_eq!(conditions(&draft), ["source regional", "modifier remux"]);

    // Alone it means the same.
    assert!(!one(App::Radarr, vec![modifier(1)]).needs_choice);
    // Beside a condition on something else too.
    let draft = one(App::Radarr, vec![modifier(1), title("a")]);
    assert!(!draft.needs_choice);
}

#[test]
fn a_sonarr_bluray_is_not_a_remux() {
    let draft = one(App::Sonarr, vec![source(6)]);
    assert_eq!(conditions(&draft), ["source bluray", "modifier none"]);
    assert_eq!(codes(&draft.notes), [NoteCode::Rewritten]);
    // Both Blu-ray sources are all of Blu-ray.
    let draft = one(App::Sonarr, vec![source(6), source(7)]);
    assert_eq!(conditions(&draft), ["source bluray"]);
}

#[test]
fn conditions_that_exclude_each_other_leave_the_format_out() {
    let draft = one(
        App::Sonarr,
        vec![with(source(3), false, true), with(source(5), false, true)],
    );
    assert_eq!(draft.state, FormatState::LeftOut);
    assert!(draft.format.is_none());
}

/// Every mix of up to three source conditions: what is imported without a
/// question matches exactly what the app matches.
#[test]
fn every_mix_of_sources_means_the_same_or_asks() {
    let options: Vec<Value> = (0..8)
        .flat_map(|v| {
            [(false, false), (false, true), (true, false), (true, true)]
                .map(|(negate, required)| with(source(v), negate, required))
        })
        .collect();
    let app_matches = |specs: &[Value], cell: &Cell| {
        let mut any = false;
        for s in specs {
            let hit = (s["fields"]["value"] == json!(cell.app_source)) != (s["negate"] == true);
            if s["required"] == true && !hit {
                return false;
            }
            any |= hit;
        }
        any
    };
    let matches = |format: &CustomFormat, cell: &Cell| {
        ["source", "modifier"].into_iter().all(|kind| {
            let (source, modifier) = formats::parts(cell.source, cell.modifier);
            let own: Vec<_> = format
                .conditions
                .iter()
                .filter(|c| c.kind.name() == kind)
                .collect();
            let hit =
                |c: &moss_release::Condition| (c.kind == source || c.kind == modifier) != c.negate;
            own.is_empty()
                || (own.iter().all(|c| !c.required || hit(c)) && own.iter().any(|c| hit(c)))
        })
    };
    let check = |specs: Vec<Value>| {
        let draft = one(App::Sonarr, specs.clone());
        let Some(format) = &draft.format else { return };
        if draft.needs_choice || codes(&draft.notes).contains(&NoteCode::Approximate) {
            return;
        }
        for cell in starr::cells(App::Sonarr, &[]) {
            assert_eq!(
                matches(format, &cell),
                app_matches(&specs, &cell),
                "{cell:?} {specs:?} {format:?}"
            );
        }
    };
    for a in &options {
        check(vec![a.clone()]);
        for b in &options {
            check(vec![a.clone(), b.clone()]);
        }
    }
}

#[test]
fn a_pattern_with_look_around_comes_in_as_it_is() {
    let look = r"\bDTS(?![ .-]?(HD|X))\b";
    let draft = one(
        App::Sonarr,
        vec![
            with(title(look), false, true),
            with(title(r"(?<!\b(remux).*?)\bx\b"), true, false),
            title(r"([._-])iTunes\1"),
        ],
    );
    assert_eq!(draft.notes, []);
    assert_eq!(conditions(&draft)[0], format!("*title {look}"));
    // What only .NET reads as plain text is written so that kownip does too.
    let draft = one(App::Radarr, vec![title(r"(?<!{)dual[([]x")]);
    assert_eq!(conditions(&draft), [r"title (?<!\{)dual[(\[]x"]);
    assert_eq!(draft.notes, []);
}

// --- left out -------------------------------------------------------------------------

#[test]
fn a_plain_condition_is_left_out_alone() {
    let draft = one(App::Sonarr, vec![title("a"), title("b(c"), title("d")]);
    assert_eq!(conditions(&draft), ["title a", "title d"]);
    assert_eq!(codes(&draft.notes), [NoteCode::Pattern]);
    assert_eq!(
        draft.notes[0].text,
        "kownip cannot read its pattern: unclosed group."
    );
    assert_eq!(draft.notes[0].condition.as_deref(), Some("c"));
}

#[test]
fn a_condition_that_limits_takes_its_format_with_it() {
    let bad = || title("[a-z-[aeiou]]");
    for specs in [
        vec![title("a"), with(bad(), false, true)],
        vec![title("a"), with(bad(), true, false)],
        // The only one of its type.
        vec![source(3), bad()],
    ] {
        let draft = one(App::Sonarr, specs);
        assert_eq!(draft.state, FormatState::LeftOut);
        assert!(draft.format.is_none());
        assert_eq!(
            codes(&draft.notes),
            [NoteCode::Pattern, NoteCode::FormatLeftOut]
        );
        assert_eq!(draft.notes[0].text, super::dotnet::SUBTRACTION);
    }
}

#[test]
fn each_value_without_a_kownip_form_says_why() {
    let mut except = spec("LanguageSpecification", json!(2));
    except["fields"]["exceptLanguage"] = json!(true);
    let mut switch = title("a");
    switch["required"] = json!("yes");
    let rows = [
        (App::Sonarr, except, NoteCode::Language),
        (
            App::Radarr,
            spec("LanguageSpecification", json!(-1)),
            NoteCode::Language,
        ),
        (
            App::Radarr,
            spec("IndexerFlagSpecification", json!(8)),
            NoteCode::Flag,
        ),
        (
            App::Sonarr,
            spec("ReleaseTypeSpecification", json!(4)),
            NoteCode::ReleaseType,
        ),
        (
            App::Sonarr,
            spec("ResolutionSpecification", json!(0)),
            NoteCode::BadValue,
        ),
        (App::Sonarr, source(99), NoteCode::BadValue),
        (App::Sonarr, title(""), NoteCode::Pattern),
        (App::Sonarr, title(&"a".repeat(501)), NoteCode::Pattern),
        (App::Sonarr, title("a{900}{900}"), NoteCode::Pattern),
        (App::Sonarr, switch, NoteCode::BadValue),
        (
            App::Sonarr,
            spec("MoonPhaseSpecification", json!(1)),
            NoteCode::UnknownKind,
        ),
    ];
    for (app, spec, want) in rows {
        let draft = one(app, vec![spec.clone()]);
        assert_eq!(draft.state, FormatState::LeftOut, "{spec}");
        assert_eq!(draft.notes[0].code, want, "{spec}");
        assert!(!draft.notes[0].text.is_empty());
    }
}

// --- which app ------------------------------------------------------------------------

#[test]
fn an_unclear_app_is_asked_for_and_never_guessed() {
    // 7 is a remux in Sonarr and a WEB-DL in Radarr.
    let unclear = starr_format("F", vec![source(7)]);
    let reading = read_formats(&unclear, None).unwrap();
    assert!(reading.needs_app);
    assert_eq!(reading.app, None);
    assert!(reading.formats.is_empty());

    let sonarr = read_formats(&unclear, Some(App::Sonarr)).unwrap();
    assert_eq!(conditions(&sonarr.formats[0]), ["modifier remux"]);
    let radarr = read_formats(&unclear, Some(App::Radarr)).unwrap();
    assert_eq!(conditions(&radarr.formats[0]), ["source web-dl"]);
    assert_eq!(radarr.app, Some(App::Radarr));

    // Nobody is asked when it makes no difference.
    let same = starr_format("F", vec![source(5), title("a")]);
    let reading = read_formats(&same, None).unwrap();
    assert!(!reading.needs_app);
    assert_eq!(reading.app, None);
}

#[test]
fn the_app_is_found_by_what_only_it_has() {
    let release_type = spec("ReleaseTypeSpecification", json!(1));
    // One format of the file says it for all of them.
    let file = json!([
        starr_format("A", vec![source(7)]),
        starr_format("B", vec![release_type.clone()]),
    ]);
    let reading = read_formats(&file, None).unwrap();
    assert_eq!(reading.app, Some(App::Sonarr));
    assert_eq!(conditions(&reading.formats[0]), ["modifier remux"]);
    for spec in [
        modifier(5),
        source(9),
        spec("EditionSpecification", json!("a")),
        spec("LanguageSpecification", json!(-1)),
    ] {
        let reading = read_formats(&starr_format("F", vec![spec]), None).unwrap();
        assert_eq!(reading.app, Some(App::Radarr));
    }
    let mixed = starr_format("F", vec![release_type, modifier(5)]);
    assert_eq!(read_formats(&mixed, None), Err(ReadError::MixedApps));
}

// --- refusals -------------------------------------------------------------------------

#[test]
fn a_file_that_cannot_be_read_says_why() {
    let here = Here::default();
    let refused = |kind: FileKind, text: &str| read(kind, text, None, &here).unwrap_err();
    let formats = FileKind::CustomFormats;
    assert!(matches!(
        refused(formats, "{\n \"name\": }"),
        ReadError::NotJson { line: 2, .. }
    ));
    for text in [
        "",
        "  \n",
        "[]",
        r#"{"kownip":"custom-formats","version":1,"formats":[]}"#,
    ] {
        assert_eq!(refused(formats, text), ReadError::Empty, "{text}");
    }
    for text in [
        "1",
        "\"a\"",
        "{}",
        r#"[{"specifications":[]},{"a":1}]"#,
        "[[]]",
    ] {
        assert_eq!(refused(formats, text), ReadError::UnknownShape, "{text}");
    }
    for text in [
        r#"{"kownip":"custom-formats","version":2}"#,
        r#"{"kownip":"moon-phases","version":1}"#,
    ] {
        assert_eq!(refused(formats, text), ReadError::NewerVersion, "{text}");
    }
    let many = Value::Array(vec![starr_format("F", vec![title("a")]); MAX_FORMATS + 1]);
    assert_eq!(refused(formats, &many.to_string()), ReadError::TooMany);
    for error in [
        ReadError::Empty,
        ReadError::UnknownShape,
        ReadError::NewerVersion,
        ReadError::TooMany,
        ReadError::MixedApps,
    ] {
        assert!(error.text().ends_with('.'), "{error:?}");
    }
}

#[test]
fn a_file_of_another_kind_names_its_page() {
    let here = Here::default();
    let files = [
        (
            FileKind::CustomFormats,
            "Formats page",
            vec![
                export_formats(&[]),
                starr_format("F", vec![title("a")]),
                json!({"name": "F", "conditions": []}),
            ],
        ),
        (
            FileKind::QualityProfiles,
            "Profiles page",
            vec![
                export_profiles(&[], &[]),
                json!({"name": "P", "cutoff": 1, "items": []}),
                json!([{"name": "P", "upgradeAllowed": true, "items": []}]),
            ],
        ),
        (
            FileKind::QualityDefinitions,
            "Quality page",
            vec![
                export_qualities(&here),
                json!([{"quality": {"id": 1, "name": "SDTV"}, "title": "SDTV", "weight": 1}]),
                json!({"trash_id": "0", "type": "movie", "qualities": []}),
            ],
        ),
    ];
    for (kind, page, values) in files {
        for value in values {
            for other in FileKind::ALL.into_iter().filter(|k| *k != kind) {
                let error = read(other, &value.to_string(), None, &here).unwrap_err();
                assert_eq!(error, ReadError::WrongKind(kind), "{value}");
                assert!(error.text().contains(page), "{}", error.text());
            }
        }
    }
}

// --- compared with this server ----------------------------------------------------------

#[test]
fn a_format_is_new_the_same_or_a_clash() {
    let here = Here {
        formats: vec![
            stored(
                "id1",
                json!({"name": "Same", "conditions": [
                    {"type": "title", "pattern": "a", "name": "x"},
                    {"type": "language", "value": "french"},
                ]}),
            ),
            stored(
                "id2",
                json!({"name": "Clash", "conditions": [{"type": "title", "pattern": "a"}]}),
            ),
            stored(
                "id3",
                json!({"name": "clash (2)", "conditions": [{"type": "title", "pattern": "a"}]}),
            ),
        ],
        ..Here::default()
    };
    let file = json!([
        starr_format(
            "same",
            vec![spec("LanguageSpecification", json!(2)), title("a")]
        ),
        starr_format("Clash", vec![title("b")]),
        starr_format("New", vec![title("c")]),
        starr_format("New", vec![title("d")]),
    ]);
    let reading = read(FileKind::CustomFormats, &file.to_string(), None, &here).unwrap();
    let got: Vec<_> = reading
        .formats
        .iter()
        .map(|f| {
            (
                f.state,
                f.existing_id.as_deref(),
                f.free_name.as_deref(),
                f.format.as_ref().unwrap().name.as_str(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (FormatState::Same, Some("id1"), None, "same"),
            (FormatState::Clash, Some("id2"), Some("Clash (3)"), "Clash"),
            (FormatState::New, None, None, "New"),
            (FormatState::New, None, None, "New (2)"),
        ]
    );
    let mut keys: Vec<_> = reading.formats.iter().map(|f| &f.key).collect();
    keys.dedup();
    assert_eq!(keys.len(), 4);
}

// --- profiles -------------------------------------------------------------------------------

fn read_profile(value: &Value, here: &Here) -> ProfileDraft {
    let reading = read(FileKind::QualityProfiles, &value.to_string(), None, here).unwrap();
    assert_eq!(reading.profiles.len(), 1, "{reading:?}");
    reading.profiles.into_iter().next().unwrap()
}

/// The steps from the first one the file names: `name: qualities`, `-` for
/// not allowed.
fn steps(profile: &Profile, count: usize) -> Vec<String> {
    profile.items[profile.items.len() - count..]
        .iter()
        .map(|i| {
            let qualities: Vec<_> = i.qualities.iter().map(|q| q.key()).collect();
            format!(
                "{}{}{}",
                if i.allowed { "" } else { "-" },
                i.name
                    .as_ref()
                    .map(|n| format!("{n}: "))
                    .unwrap_or_default(),
                qualities.join(" ")
            )
        })
        .collect()
}

fn api_profile() -> Value {
    json!({
        "id": 3,
        "name": "HD",
        "upgradeAllowed": true,
        "cutoff": 1001,
        "items": [
            {"quality": {"id": 1, "name": "SDTV", "source": "television", "resolution": 480}, "items": [], "allowed": false},
            {"id": 1001, "name": "WEB 1080p", "allowed": true, "items": [
                {"quality": {"id": 3, "name": "WEBDL-1080p"}, "items": [], "allowed": true},
                {"quality": {"id": 15, "name": "WEBRip-1080p"}, "items": [], "allowed": true},
            ]},
            {"quality": {"id": 20, "name": "Bluray-1080p Remux"}, "items": [], "allowed": true},
        ],
        "minFormatScore": 5,
        "cutoffFormatScore": 100,
        "minUpgradeFormatScore": 10,
        "formatItems": [
            {"format": 1, "name": "hdr", "score": 50},
            {"format": 2, "name": "Gone", "score": -10},
            {"format": 3, "name": "Zero", "score": 0},
        ],
    })
}

#[test]
fn a_profile_of_the_api_keeps_order_groups_cutoff_and_scores() {
    let here = Here {
        formats: vec![stored(
            "id1",
            json!({"name": "HDR", "conditions": [{"type": "title", "pattern": "hdr"}]}),
        )],
        ..Here::default()
    };
    let draft = read_profile(&api_profile(), &here);
    let profile = draft.profile.unwrap();
    assert_eq!(
        steps(&profile, 3),
        [
            "-sdtv",
            "WEB 1080p: webdl-1080p webrip-1080p",
            "remux-1080p"
        ]
    );
    assert_eq!(
        profile.items[profile.cutoff].name.as_deref(),
        Some("WEB 1080p")
    );
    assert!(profile.upgrade_allowed);
    assert_eq!(
        (
            profile.formats.min,
            profile.formats.cutoff,
            profile.formats.min_upgrade
        ),
        (5, 100, 10)
    );
    assert_eq!(profile.scores.len(), 1);
    assert_eq!(profile.scores[0].format, "id1");
    assert_eq!(profile.scores[0].score, 50);
    // Every quality is in the profile; those the file lacks rank lowest.
    let all: usize = profile.items.iter().map(|i| i.qualities.len()).sum();
    assert_eq!(all, Quality::all().count());
    assert!(profile.items[..profile.items.len() - 3]
        .iter()
        .all(|i| !i.allowed));
    // The format that is not here is named; a score of 0 says nothing.
    assert_eq!(codes(&draft.notes), [NoteCode::ScoreLeftOut]);
    assert!(draft.notes[0].text.contains("Gone"));
    assert!(!draft.notes[0].text.contains("Zero"));
}

#[test]
fn a_profile_of_a_guide_is_best_first_and_has_no_scores() {
    let value = json!({
        "trash_id": "0",
        "name": "Guide HD",
        "upgradeAllowed": true,
        "cutoff": "Bluray-1080p",
        "minFormatScore": 0,
        "cutoffFormatScore": 10000,
        "minUpgradeFormatScore": 0,
        "language": "Original",
        "items": [
            {"name": "Bluray-1080p", "allowed": true},
            {"name": "WEB 1080p", "allowed": true, "items": ["WEBDL-1080p", "WEBRip-1080p"]},
            {"name": "Remux-1080p", "allowed": false},
        ],
        "formatItems": {"HDR": "abc"},
    });
    let draft = read_profile(&value, &Here::default());
    let profile = draft.profile.unwrap();
    assert_eq!(
        steps(&profile, 3),
        [
            "-remux-1080p",
            "WEB 1080p: webdl-1080p webrip-1080p",
            "bluray-1080p"
        ]
    );
    assert_eq!(
        profile.items[profile.cutoff].qualities,
        [Quality::Bluray1080p]
    );
    assert_eq!(profile.formats.min_upgrade, 1);
    assert!(profile.scores.is_empty());
    assert_eq!(
        codes(&draft.notes),
        [
            NoteCode::ScoreChanged,
            NoteCode::ScoreLeftOut,
            NoteCode::ProfileLanguage
        ]
    );
}

#[test]
fn a_profile_says_what_it_changed() {
    let here = Here {
        profile_names: vec!["hd".into(), "HD (2)".into()],
        ..Here::default()
    };
    let mut value = api_profile();
    value["formatItems"] = json!([]);
    value["cutoff"] = json!(1);
    value["cutoffFormatScore"] = json!(3);
    value["items"]
        .as_array_mut()
        .unwrap()
        .push(json!({"quality": {"id": 900, "name": "Holo-8K"}, "items": [], "allowed": true}));
    let draft = read_profile(&value, &here);
    assert_eq!(draft.name, "HD");
    let profile = draft.profile.unwrap();
    // The cutoff was SDTV, which is not allowed: the next allowed step.
    assert_eq!(
        profile.items[profile.cutoff].name.as_deref(),
        Some("WEB 1080p")
    );
    assert_eq!(profile.formats.cutoff, 5);
    assert_eq!(profile.name, "HD (3)");
    assert_eq!(
        codes(&draft.notes),
        [
            NoteCode::UnknownQuality,
            NoteCode::CutoffMoved,
            NoteCode::ScoreChanged,
            NoteCode::Renamed
        ]
    );

    for item in value["items"].as_array_mut().unwrap() {
        item["allowed"] = json!(false);
    }
    let draft = read_profile(&value, &here);
    assert!(draft.profile.is_none());
    assert_eq!(
        draft.notes.last().map(|n| n.code),
        Some(NoteCode::ProfileLeftOut)
    );
}

#[test]
fn sizes_in_a_profile_are_kept_only_where_they_differ_from_here() {
    let here = Here::default();
    let same = Quality::Remux1080p.default_limits();
    let mut value = api_profile();
    value["formatItems"] = json!([]);
    value["items"][0]["minSize"] = json!(1);
    value["items"][0]["preferredSize"] = json!(5);
    value["items"][0]["maxSize"] = json!(null);
    value["items"][2]["minSize"] = json!(same.min);
    value["items"][2]["preferredSize"] = json!(same.preferred);
    value["items"][2]["maxSize"] = json!(0);
    let profile = read_profile(&value, &here).profile.unwrap();
    assert_eq!(profile.sizes.len(), 1);
    assert_eq!(profile.sizes[0].quality, Quality::Sdtv);
    assert_eq!(
        profile.sizes[0].limits,
        SizeLimits {
            min: 1.0,
            preferred: Some(5.0),
            max: None
        }
    );
}

#[test]
fn a_kownip_profile_brings_its_formats() {
    let format = |pattern: &str| json!({"name": "HDR", "conditions": [{"type": "title", "pattern": pattern}]});
    let file = |pattern: &str| {
        json!({
            "kownip": "quality-profiles",
            "version": 1,
            "profiles": [{
                "name": "P",
                "items": [{"qualities": ["sdtv"], "allowed": true}],
                "cutoff": 0,
                "upgrade_allowed": false,
                "scores": [
                    {"format": "HDR", "score": 5},
                    {"format": "Stored", "score": 6},
                    {"format": "Nowhere", "score": 7},
                ],
            }],
            "formats": [format(pattern)],
        })
    };
    let here = Here {
        formats: vec![
            stored("id1", format("a")),
            stored(
                "id2",
                json!({"name": "Stored", "conditions": [{"type": "title", "pattern": "s"}]}),
            ),
        ],
        ..Here::default()
    };
    for (pattern, state) in [("a", FormatState::Same), ("b", FormatState::Clash)] {
        let reading = read(
            FileKind::QualityProfiles,
            &file(pattern).to_string(),
            None,
            &here,
        )
        .unwrap();
        assert_eq!(reading.formats[0].state, state);
        assert_eq!(reading.formats[0].existing_id.as_deref(), Some("id1"));
        let draft = &reading.profiles[0];
        let scores = &draft.profile.as_ref().unwrap().scores;
        assert_eq!(scores.len(), 2);
        assert_eq!(scores[0].format, reading.formats[0].key);
        assert_eq!(scores[1].format, "id2");
        assert_eq!(codes(&draft.notes), [NoteCode::ScoreLeftOut]);
        assert!(draft.notes[0].text.contains("Nowhere"));
    }
}

// --- quality definitions --------------------------------------------------------------------

fn read_qualities(value: &Value, here: &Here) -> Reading {
    read(FileKind::QualityDefinitions, &value.to_string(), None, here).unwrap()
}

#[test]
fn quality_definitions_show_old_and_new_values() {
    let mut here = Here::default();
    here.titles.insert(Quality::Dvd, "Disc".into());
    let value = json!([
        {"id": 1, "quality": {"id": 1, "name": "SDTV"}, "title": "SDTV", "weight": 1,
         "minSize": 1, "maxSize": null, "preferredSize": 9},
        {"id": 2, "quality": {"id": 2, "name": "DVD"}, "title": "My DVD", "weight": 2},
        {"id": 3, "quality": {"id": 20, "name": "Bluray-1080p Remux"}, "title": "Bluray-1080p Remux",
         "weight": 3, "minSize": 20, "maxSize": 0, "preferredSize": 100},
        {"id": 4, "quality": {"id": 4, "name": "HDTV-720p"}, "title": "HDTV-720p", "weight": 4,
         "minSize": 50, "maxSize": 10},
        {"id": 5, "quality": {"id": 900, "name": "Holo-8K"}, "title": "Holo-8K", "weight": 5},
    ]);
    let reading = read_qualities(&value, &here);
    let find = |q: Quality| reading.qualities.iter().find(|d| d.quality == q).unwrap();
    let sdtv = find(Quality::Sdtv);
    assert!(sdtv.changed);
    assert_eq!(
        sdtv.limits,
        Some(SizeLimits {
            min: 1.0,
            preferred: Some(9.0),
            max: None
        })
    );
    assert_eq!(sdtv.current_limits, Quality::Sdtv.default_limits());
    assert_eq!(sdtv.title, None);
    let dvd = find(Quality::Dvd);
    assert_eq!(dvd.limits, None);
    assert_eq!(dvd.title.as_deref(), Some("My DVD"));
    assert_eq!(dvd.current_title, "Disc");
    // The app's own name for a remux is not a title someone chose.
    let remux = find(Quality::Remux1080p);
    assert_eq!(remux.title, None);
    assert!(!remux.changed);
    // Limits that cannot be used change nothing.
    assert_eq!(find(Quality::Hdtv720p).limits, None);
    assert_eq!(
        codes(&reading.notes),
        [NoteCode::BadSize, NoteCode::UnknownQuality]
    );
    // A quality the file does not name is not in the reading.
    assert_eq!(reading.qualities.len(), 4);
}

#[test]
fn the_quality_sizes_of_a_guide_are_read() {
    let value = json!({
        "trash_id": "0",
        "type": "movie",
        "qualities": [
            {"quality": "HDTV-720p", "min": 17.1, "preferred": 1999, "max": 2000},
            {"quality": "Remux-2160p", "min": 187.4, "preferred": 1999, "max": 2000},
        ],
    });
    let reading = read_qualities(&value, &Here::default());
    assert!(!reading.needs_app);
    assert_eq!(reading.qualities.len(), 2);
    assert_eq!(
        reading.qualities[0].limits,
        Some(SizeLimits {
            min: 17.1,
            preferred: Some(1999.0),
            max: Some(2000.0)
        })
    );
    assert_eq!(reading.qualities[1].quality, Quality::Remux2160p);
}
