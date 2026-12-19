//! Quality definitions: the size limits and the title of each quality.

use std::collections::HashSet;

use serde::Serialize;
use serde_json::Value;

use moss_release::{Quality, SizeLimits};

use super::starr::{App, Signs};
use super::{quality_label, quality_of, quality_signs, sizes_of, text_of, Here, Note, NoteCode};

/// The longest title of a quality, in characters.
pub const MAX_TITLE: usize = 100;

/// One quality of a file, beside its values here.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QualityDraft {
    /// The quality.
    pub quality: Quality,
    /// Its name.
    pub name: &'static str,
    /// The limits of the file. `None` when it has none to use.
    pub limits: Option<SizeLimits>,
    /// The title of the file. `None` when it has none to use.
    pub title: Option<String>,
    /// The limits in effect here.
    pub current_limits: SizeLimits,
    /// The title in effect here.
    pub current_title: String,
    /// The file has other values than this server.
    pub changed: bool,
}

/// One quality as a file writes it.
struct Entry {
    quality: Quality,
    limits: Option<SizeLimits>,
    title: Option<String>,
}

/// The qualities of a kownip file.
pub(super) fn own(items: &[&Value], here: &Here) -> (Vec<QualityDraft>, Vec<Note>) {
    place(items, here, |item| {
        let quality = item
            .get("quality")
            .and_then(Value::as_str)
            .and_then(Quality::from_key)?;
        Some(Entry {
            quality,
            limits: sizes_of(item, "min", "preferred", "max"),
            title: text_of(item.get("title")),
        })
    })
}

/// The qualities of a Sonarr or Radarr file, or of a guide.
pub(super) fn translate(items: &[&Value], app: App, here: &Here) -> (Vec<QualityDraft>, Vec<Note>) {
    place(items, here, |item| {
        let named = item.get("quality")?;
        let quality = quality_of(named, app)?;
        // The app's own name for the quality is not a title someone chose.
        let own_name = named.get("name").and_then(Value::as_str);
        let title = text_of(item.get("title"))
            .filter(|t| Some(t.as_str()) != own_name && own_quality(t) != Some(quality));
        Some(Entry {
            quality,
            limits: sizes_of(item, "minSize", "preferredSize", "maxSize")
                .or_else(|| sizes_of(item, "min", "preferred", "max")),
            title,
        })
    })
}

fn own_quality(title: &str) -> Option<Quality> {
    super::starr::quality_by_name(title)
}

/// Notes what in the entry only one of the apps can have written.
pub(super) fn signs(item: &Value, signs: &mut Signs) {
    if let Some(quality) = item.get("quality") {
        quality_signs(quality, signs);
    }
}

fn place(
    items: &[&Value],
    here: &Here,
    entry: impl Fn(&Value) -> Option<Entry>,
) -> (Vec<QualityDraft>, Vec<Note>) {
    let mut out: Vec<QualityDraft> = Vec::new();
    let mut notes: Vec<Note> = Vec::new();
    let mut seen: HashSet<Quality> = HashSet::new();
    for item in items {
        let Some(mut found) = entry(item) else {
            let label = quality_label(item.get("quality").unwrap_or(&Value::Null));
            notes.push(Note::new(
                NoteCode::UnknownQuality,
                format!("kownip does not have the quality {label}. It is left out."),
            ));
            continue;
        };
        let name = found.quality.name();
        if !seen.insert(found.quality) {
            notes.push(Note::new(
                NoteCode::BadValue,
                format!("{name} is in the file more than once. The first one is used."),
            ));
            continue;
        }
        if let Some(Err(e)) = found.limits.map(|l| l.validate()) {
            notes.push(Note::new(
                NoteCode::BadSize,
                format!("The sizes of {name} are left out. {}", e.text()),
            ));
            found.limits = None;
        }
        let title = found
            .title
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        let title = match title {
            Some(t) if t.chars().count() > MAX_TITLE => {
                notes.push(Note::new(
                    NoteCode::BadValue,
                    format!(
                        "The title of {name} is left out. It has more than {MAX_TITLE} characters."
                    ),
                ));
                None
            }
            other => other,
        };
        let current_limits = here.limits_of(found.quality);
        let current_title = here.title_of(found.quality);
        out.push(QualityDraft {
            quality: found.quality,
            name,
            changed: found.limits.is_some_and(|l| l != current_limits)
                || title.as_ref().is_some_and(|t| *t != current_title),
            limits: found.limits,
            title,
            current_limits,
            current_title,
        });
    }
    out.sort_by_key(|q| q.quality);
    (out, notes)
}
