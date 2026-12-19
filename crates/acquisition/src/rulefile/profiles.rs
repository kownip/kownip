//! Quality profiles: kownip's own JSON, and the JSON of Sonarr, Radarr and
//! their guides as a kownip profile. `docs/importer.md` 5.1 to 5.3.

use std::collections::HashSet;

use serde_json::Value;

use moss_release::{FormatScore, FormatScores, Item, Profile, Quality, QualitySize, MAX_SCORE};

use super::starr::{App, Signs};
use super::{
    integer, name_key, quality_label, quality_of, quality_signs, sizes_of, text_of, FormatDraft,
    FormatState, Here, Note, NoteCode, ProfileDraft,
};

fn left_out(name: String, mut notes: Vec<Note>, why: String) -> ProfileDraft {
    notes.push(Note::new(
        NoteCode::ProfileLeftOut,
        format!("The profile is left out. {why}"),
    ));
    ProfileDraft {
        name,
        guide_id: None,
        profile: None,
        notes,
    }
}

/// The last step of both readers: a profile that breaks a rule is not a
/// draft.
fn finish(profile: Profile, notes: Vec<Note>) -> ProfileDraft {
    match profile.validate() {
        Ok(()) => ProfileDraft {
            name: profile.name.clone(),
            guide_id: None,
            profile: Some(profile),
            notes,
        },
        Err(e) => left_out(profile.name, notes, e.to_string()),
    }
}

fn score_note(names: &[String], why: &str) -> Option<Note> {
    const SHOWN: usize = 20;
    if names.is_empty() {
        return None;
    }
    let mut list = names
        .iter()
        .take(SHOWN)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    if names.len() > SHOWN {
        list.push_str(&format!(" and {} more", names.len() - SHOWN));
    }
    Some(Note::new(NoteCode::ScoreLeftOut, format!("{why} {list}.")))
}

// --- kownip's own ----------------------------------------------------------------

/// A profile of a kownip file, which carries `formats`.
pub(super) fn own(value: &Value, formats: &[FormatDraft], here: &Here) -> ProfileDraft {
    let name = text_of(value.get("name")).unwrap_or_default();
    let mut profile: Profile = match serde_json::from_value(value.clone()) {
        Ok(profile) => profile,
        Err(e) => return left_out(name, Vec::new(), format!("kownip cannot read it: {e}.")),
    };
    profile.name = profile.name.trim().to_string();
    let mut missing: Vec<String> = Vec::new();
    profile.scores.retain_mut(|score| {
        let key = name_key(&score.format);
        let carried = formats
            .iter()
            .find(|f| f.state != FormatState::LeftOut && name_key(&f.name) == key);
        let found = match carried {
            Some(format) => Some(format.key.clone()),
            None => here.format_named(&score.format).map(|f| f.id.clone()),
        };
        match found {
            Some(key) => {
                score.format = key;
                true
            }
            None => {
                missing.push(score.format.chars().take(100).collect());
                false
            }
        }
    });
    let notes = score_note(
        &missing,
        "The scores of these formats are left out, because the formats are not here:",
    )
    .into_iter()
    .collect();
    finish(profile, notes)
}

// --- Sonarr and Radarr -------------------------------------------------------------

/// Notes what in the profile only one of the apps can have written.
pub(super) fn signs(raw: &Value, signs: &mut Signs) {
    if raw.get("language").is_some_and(|l| !l.is_null()) {
        signs.add(App::Radarr);
    }
    for item in list(raw, "items") {
        for (quality, _) in qualities_of(item) {
            quality_signs(quality, signs);
        }
    }
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// The qualities of one item, each with the object that can hold its sizes.
/// The API writes `{quality}` or a group `{name, items: [{quality}]}`; a
/// guide writes `{name}` or `{name, items: ["WEBDL-1080p", …]}`.
fn qualities_of(item: &Value) -> Vec<(&Value, &Value)> {
    let single = |v: &'_ Value| v.get("quality").is_some_and(|q| !q.is_null());
    let group = list(item, "items");
    if !group.is_empty() {
        return group
            .iter()
            .map(|g| {
                if single(g) {
                    (&g["quality"], g)
                } else {
                    (g, g)
                }
            })
            .collect();
    }
    if single(item) {
        vec![(&item["quality"], item)]
    } else if item.get("name").is_some() {
        vec![(item, item)]
    } else {
        Vec::new()
    }
}

/// Whether the item, or a quality in it, is the one the profile's `cutoff`
/// names: by number in the API, by name in a guide.
fn is_cutoff(item: &Value, cutoff: &Value) -> bool {
    let names = |v: &Value| match cutoff {
        Value::String(name) => {
            v.as_str() == Some(name) || v.get("name").and_then(Value::as_str) == Some(name)
        }
        _ => {
            let cutoff = integer(cutoff);
            cutoff.is_some() && v.get("id").and_then(integer) == cutoff
        }
    };
    names(item) || qualities_of(item).iter().any(|(q, _)| names(q))
}

/// The profile `raw` of `app`.
pub(super) fn translate(raw: &Value, app: App, here: &Here) -> ProfileDraft {
    let name = text_of(raw.get("name"))
        .unwrap_or_default()
        .trim()
        .to_string();
    let mut notes: Vec<Note> = Vec::new();
    let cutoff = raw.get("cutoff").cloned().unwrap_or(Value::Null);
    // A guide names the cutoff and lists the best quality first; the apps
    // give its number and list the worst first, like kownip.
    let mut raw_items: Vec<&Value> = list(raw, "items").iter().collect();
    if cutoff.is_string() {
        raw_items.reverse();
    }

    let mut items: Vec<Item> = Vec::new();
    let mut sizes: Vec<QualitySize> = Vec::new();
    let mut cutoff_at: Option<usize> = None;
    let mut seen: HashSet<Quality> = HashSet::new();
    let mut group_names: HashSet<String> = HashSet::new();
    for raw_item in raw_items {
        let wanted = is_cutoff(raw_item, &cutoff);
        let mut qualities: Vec<Quality> = Vec::new();
        for (value, holder) in qualities_of(raw_item) {
            let Some(quality) = quality_of(value, app) else {
                notes.push(Note::new(
                    NoteCode::UnknownQuality,
                    format!(
                        "kownip does not have the quality {}. It is left out.",
                        quality_label(value)
                    ),
                ));
                continue;
            };
            if !seen.insert(quality) {
                notes.push(Note::new(
                    NoteCode::BadValue,
                    format!("{quality} is in the profile more than once. The first one is used."),
                ));
                continue;
            }
            qualities.push(quality);
            // Sonarr 5 keeps the sizes in the profile. Those that are in
            // effect here already need no entry.
            let Some(limits) = sizes_of(holder, "minSize", "preferredSize", "maxSize") else {
                continue;
            };
            match limits.validate() {
                Err(e) => notes.push(Note::new(
                    NoteCode::BadSize,
                    format!("The sizes of {quality} are left out. {}", e.text()),
                )),
                Ok(()) if limits == here.limits_of(quality) => {}
                Ok(()) => sizes.push(QualitySize { quality, limits }),
            }
        }
        if qualities.is_empty() {
            continue;
        }
        let group = if list(raw_item, "items").is_empty() {
            None
        } else {
            let wish = text_of(raw_item.get("name"))
                .map(|n| n.trim().to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "Group".into());
            Some(if group_names.insert(name_key(&wish)) {
                wish
            } else {
                super::free_name(&wish, &mut group_names)
            })
        };
        if wanted {
            cutoff_at = Some(items.len());
        }
        items.push(Item {
            name: group,
            qualities,
            allowed: raw_item.get("allowed").and_then(Value::as_bool) == Some(true),
        });
    }
    if items.is_empty() {
        return left_out(name, notes, "It has no quality kownip knows.".into());
    }
    let Some(best) = items.iter().rposition(|i| i.allowed) else {
        return left_out(name, notes, "It allows no quality.".into());
    };
    let cutoff = match cutoff_at {
        Some(at) if items[at].allowed => at,
        // The apps replace nothing at or above the cutoff. The first allowed
        // quality from there up is the same limit.
        found => {
            let at = found
                .and_then(|from| (from..=best).find(|i| items[*i].allowed))
                .unwrap_or(best);
            notes.push(Note::new(
                NoteCode::CutoffMoved,
                format!(
                    "The cutoff of the file is not one of the allowed qualities. The new cutoff is {}.",
                    label(&items[at])
                ),
            ));
            at
        }
    };
    // The qualities the app does not have rank below all others.
    let rest: Vec<Item> = Quality::all()
        .filter(|q| !seen.contains(q))
        .map(|q| Item {
            name: None,
            qualities: vec![q],
            allowed: false,
        })
        .collect();
    let cutoff = cutoff + rest.len();
    let items: Vec<Item> = rest.into_iter().chain(items).collect();

    let formats = score_settings(raw, &mut notes);
    let scores = scores(raw, here, &mut notes);
    if let Some(language) = language_name(raw) {
        notes.push(Note::new(
            NoteCode::ProfileLanguage,
            format!(
                "The profile asks for the language {language}. A kownip profile has no language: use a custom format with a language condition."
            ),
        ));
    }
    finish(
        Profile {
            name,
            items,
            cutoff,
            upgrade_allowed: raw
                .get("upgradeAllowed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            formats,
            scores,
            sizes,
        },
        notes,
    )
}

/// What to call a step: the name of its group, or of its quality.
pub(super) fn label(item: &Item) -> String {
    match (&item.name, item.qualities.first()) {
        (Some(name), _) => name.clone(),
        (None, Some(quality)) => quality.name().to_string(),
        (None, None) => String::new(),
    }
}

fn clamp(value: i64) -> i32 {
    i32::try_from(value.clamp(-i64::from(MAX_SCORE), i64::from(MAX_SCORE))).unwrap_or(MAX_SCORE)
}

fn score_settings(raw: &Value, notes: &mut Vec<Note>) -> FormatScores {
    let mut changed = |text: String| notes.push(Note::new(NoteCode::ScoreChanged, text));
    let mut setting = |key: &str, what: &str, none: i64| {
        let value = raw.get(key).and_then(integer).unwrap_or(none);
        let out = clamp(value);
        if i64::from(out) != value {
            changed(format!("{what} is {out}, the largest value in kownip."));
        }
        out
    };
    let min = setting("minFormatScore", "The minimum score", 0);
    let mut cutoff = setting("cutoffFormatScore", "The cutoff score", 0);
    let mut min_upgrade = setting("minUpgradeFormatScore", "The minimum upgrade score", 1);
    if min_upgrade < 1 {
        changed("The minimum upgrade score is 1, the smallest value in kownip.".into());
        min_upgrade = 1;
    }
    if cutoff > 0 && cutoff < min {
        changed(format!(
            "The cutoff score is {min}, because it must not be below the minimum score."
        ));
        cutoff = min;
    }
    FormatScores {
        min,
        cutoff,
        min_upgrade,
    }
}

/// The scores of formats that are on this server under the same name. The
/// file does not hold the formats themselves.
fn scores(raw: &Value, here: &Here, notes: &mut Vec<Note>) -> Vec<FormatScore> {
    // A guide lists the formats to use, without scores.
    if let Some(names) = raw.get("formatItems").and_then(Value::as_object) {
        let names: Vec<String> = names
            .keys()
            .map(|n| n.chars().take(100).collect())
            .collect();
        notes.extend(score_note(
            &names,
            "The file names these formats but not their scores. Set the scores in the profile:",
        ));
        return Vec::new();
    }
    let mut out: Vec<FormatScore> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for item in list(raw, "formatItems") {
        let score = item.get("score").and_then(integer).unwrap_or(0);
        if score == 0 {
            continue;
        }
        let name = text_of(item.get("name")).unwrap_or_else(|| "a format with no name".into());
        match here.format_named(&name) {
            Some(stored) if out.iter().all(|s| s.format != stored.id) => {
                if i64::from(clamp(score)) != score {
                    notes.push(Note::new(
                        NoteCode::ScoreChanged,
                        format!(
                            "The score of {name} is {}, the largest value in kownip.",
                            clamp(score)
                        ),
                    ));
                }
                out.push(FormatScore {
                    format: stored.id.clone(),
                    score: clamp(score),
                });
            }
            Some(_) => {}
            None => missing.push(name.chars().take(100).collect()),
        }
    }
    notes.extend(score_note(
        &missing,
        "The scores of these formats are left out, because the formats are not here. Import the formats first:",
    ));
    out
}

/// Radarr's language of the profile, unless it is "Any".
fn language_name(raw: &Value) -> Option<String> {
    let language = raw.get("language")?;
    let name = language
        .as_str()
        .or_else(|| language.get("name")?.as_str())?;
    (!name.eq_ignore_ascii_case("any")).then(|| name.chars().take(60).collect())
}
