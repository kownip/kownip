//! Rule files: custom formats, quality profiles and quality definitions as
//! JSON that a person can keep, give to someone and import again.
//!
//! [`read`] takes the text of a file and says what it holds: kownip's own
//! file, an export or an API answer of Sonarr or Radarr, or a file of the
//! public guides for them. It is pure: it stores nothing, opens no path and
//! no address that the text names, and never guesses which app a file is
//! from when the answer depends on it. What it returns is a draft and a
//! report of everything that was changed or left out. The write is
//! [`crate::quality::Store::import_rules`].
//!
//! The translation is `docs/importer.md` 5: [`starr`] holds the numbers of
//! the two apps, [`formats`], [`profiles`] and [`qualities`] one kind each.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use moss_release::{CustomFormat, Profile, Quality, SizeLimits};

use crate::quality::{StoredFormat, StoredProfile};

mod dotnet;
mod formats;
pub mod presets;
mod profiles;
mod qualities;
mod starr;

#[cfg(test)]
mod props;
#[cfg(test)]
mod tests;

pub use qualities::{QualityDraft, MAX_TITLE};
pub use starr::App;

use formats::Patterns;
use starr::Signs;

/// The version of the files kownip writes.
pub const VERSION: u64 = 1;
/// The most custom formats one file may hold.
pub const MAX_FORMATS: usize = 500;
/// The most quality profiles one file may hold.
pub const MAX_PROFILES: usize = 100;
/// The most conditions in the formats of one file.
const MAX_FILE_CONDITIONS: usize = 4_000;
/// The most entries in a list of qualities. Neither app has as many.
const MAX_QUALITIES: usize = 200;

/// What a rule file holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FileKind {
    /// Custom formats.
    CustomFormats,
    /// Quality profiles, with the custom formats they score.
    QualityProfiles,
    /// Size limits and titles of the qualities.
    QualityDefinitions,
}

impl FileKind {
    /// Every kind.
    pub const ALL: [FileKind; 3] = [
        FileKind::CustomFormats,
        FileKind::QualityProfiles,
        FileKind::QualityDefinitions,
    ];

    /// The text key: in a file, in a path of the API.
    pub fn key(self) -> &'static str {
        match self {
            FileKind::CustomFormats => "custom-formats",
            FileKind::QualityProfiles => "quality-profiles",
            FileKind::QualityDefinitions => "quality-definitions",
        }
    }

    /// The kind with this key.
    pub fn from_key(key: &str) -> Option<FileKind> {
        FileKind::ALL.into_iter().find(|k| k.key() == key)
    }

    /// The words for a person.
    fn words(self) -> &'static str {
        match self {
            FileKind::CustomFormats => "custom formats",
            FileKind::QualityProfiles => "quality profiles",
            FileKind::QualityDefinitions => "quality definitions",
        }
    }

    /// The admin page that imports it.
    fn page(self) -> &'static str {
        match self {
            FileKind::CustomFormats => "Formats",
            FileKind::QualityProfiles => "Profiles",
            FileKind::QualityDefinitions => "Quality",
        }
    }
}

/// Why a file cannot be read at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    /// The text is not JSON.
    NotJson {
        /// The line of the mistake, from 1.
        line: usize,
        /// The column of the mistake.
        column: usize,
    },
    /// The file holds nothing to import.
    Empty,
    /// JSON, but not of kownip, Sonarr, Radarr or the guides.
    UnknownShape,
    /// The file holds another kind than the one asked for.
    WrongKind(FileKind),
    /// A kownip file of a version this build does not know.
    NewerVersion,
    /// More formats, profiles or conditions than one file may hold.
    TooMany,
    /// The file has parts only Sonarr writes and parts only Radarr writes.
    MixedApps,
}

impl ReadError {
    /// A stable code, for the API.
    pub fn code(&self) -> &'static str {
        match self {
            ReadError::NotJson { .. } => "not_json",
            ReadError::Empty => "empty",
            ReadError::UnknownShape => "unknown_shape",
            ReadError::WrongKind(_) => "wrong_kind",
            ReadError::NewerVersion => "newer_version",
            ReadError::TooMany => "too_many",
            ReadError::MixedApps => "mixed_apps",
        }
    }

    /// A sentence for a person.
    pub fn text(&self) -> String {
        match self {
            ReadError::NotJson { line, column } => {
                format!("This is not valid JSON. The mistake is at line {line}, column {column}.")
            }
            ReadError::Empty => "There is nothing to import in this file.".into(),
            ReadError::UnknownShape => {
                "kownip does not know this file. It reads its own exports, exports from Sonarr and Radarr, and the JSON of the TRaSH Guides."
                    .into()
            }
            ReadError::WrongKind(kind) => format!(
                "This file holds {}. Import it on the {} page.",
                kind.words(),
                kind.page()
            ),
            ReadError::NewerVersion => {
                "This file is from a newer version of kownip. Update this server to import it."
                    .into()
            }
            ReadError::TooMany => format!(
                "This file is too large. It may hold {MAX_FORMATS} custom formats, {MAX_PROFILES} quality profiles and {MAX_FILE_CONDITIONS} conditions."
            ),
            ReadError::MixedApps => {
                "This file mixes Sonarr and Radarr. Import what is from Sonarr and what is from Radarr separately."
                    .into()
            }
        }
    }
}

/// What a [`Note`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteCode {
    /// kownip's pattern engine cannot take a pattern.
    Pattern,
    /// A language kownip cannot test for.
    Language,
    /// An indexer flag kownip does not have.
    Flag,
    /// A release type kownip does not have.
    ReleaseType,
    /// A condition of a kind kownip does not have.
    UnknownKind,
    /// A value that is missing or wrong.
    BadValue,
    /// The whole format is left out.
    FormatLeftOut,
    /// The source conditions were rewritten with the same meaning.
    Rewritten,
    /// The translation does not mean exactly the same.
    Approximate,
    /// It has another name here, because its own is taken.
    Renamed,
    /// A quality kownip does not have.
    UnknownQuality,
    /// Size limits that are not usable.
    BadSize,
    /// The cutoff of a profile is another quality.
    CutoffMoved,
    /// A score that is left out.
    ScoreLeftOut,
    /// A score setting that was changed.
    ScoreChanged,
    /// The profile's language, which kownip profiles do not have.
    ProfileLanguage,
    /// The whole profile is left out.
    ProfileLeftOut,
}

/// One line of the report: what was changed or left out, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Note {
    /// What it is about.
    pub code: NoteCode,
    /// A sentence for a person.
    pub text: String,
    /// The name of the condition it is about, when it is about one.
    pub condition: Option<String>,
}

impl Note {
    fn new(code: NoteCode, text: impl Into<String>) -> Note {
        Note {
            code,
            text: text.into(),
            condition: None,
        }
    }

    fn of_condition(code: NoteCode, text: impl Into<String>, condition: &str) -> Note {
        let name = condition.trim();
        Note {
            code,
            text: text.into(),
            condition: Some(if name.is_empty() {
                "Condition with no name".into()
            } else {
                name.chars().take(100).collect()
            }),
        }
    }
}

/// How a format of a file compares with the formats of this server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FormatState {
    /// No format here has its name.
    New,
    /// The same name and the same conditions.
    Same,
    /// The same name and other conditions.
    Clash,
    /// A preset: a format here from the same entry of the guide, changed here.
    Changed,
    /// A preset: a format here from an older version of the same entry.
    Older,
    /// It cannot be imported; its notes say why.
    LeftOut,
}

/// A custom format of a file.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FormatDraft {
    /// Its key in this reading. The scores of the profiles name it so.
    #[serde(rename = "ref")]
    pub key: String,
    /// Its name in the file.
    pub name: String,
    /// How it compares with the formats here.
    pub state: FormatState,
    /// The format here with the same name, or from the same entry of the
    /// guide.
    pub existing_id: Option<String>,
    /// The entry of the guide it is. `None` in the reading of a file.
    pub guide_id: Option<String>,
    /// With `clash`: a name that is free, to add it beside the one here.
    pub free_name: Option<String>,
    /// The translation does not match the same releases: a person chooses to
    /// take it as translated or to leave it out.
    pub needs_choice: bool,
    /// With `needs_choice`: the conditions at issue as the app has them.
    pub source: Vec<String>,
    /// The format, ready to store. `None` when it is left out.
    pub format: Option<CustomFormat>,
    /// What was changed or left out.
    pub notes: Vec<Note>,
}

/// A quality profile of a file.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProfileDraft {
    /// Its name in the file.
    pub name: String,
    /// The entry of the guide it is. `None` in the reading of a file.
    pub guide_id: Option<String>,
    /// The profile, under a name that is free. A score names its format by
    /// the key of a [`FormatDraft`] or the id of a format here. `None` when
    /// the profile is left out.
    pub profile: Option<Profile>,
    /// What was changed or left out.
    pub notes: Vec<Note>,
}

/// What a file holds, compared with this server. Nothing is stored.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Reading {
    /// The kind of file.
    pub kind: FileKind,
    /// The app it is from. `None` for a kownip file, and when both apps mean
    /// the same by it.
    pub app: Option<App>,
    /// The file can be from either app and means something else in each. The
    /// lists are empty: read it again with the app.
    pub needs_app: bool,
    /// The custom formats (also those a profile file carries).
    pub formats: Vec<FormatDraft>,
    /// The quality profiles.
    pub profiles: Vec<ProfileDraft>,
    /// The quality definitions.
    pub qualities: Vec<QualityDraft>,
    /// Notes about the file as a whole.
    pub notes: Vec<Note>,
}

/// What this server has now: what a file is compared with.
#[derive(Debug, Clone, Default)]
pub struct Here {
    /// Every custom format.
    pub formats: Vec<StoredFormat>,
    /// The name of every quality profile.
    pub profile_names: Vec<String>,
    /// The size limits that were changed.
    pub limits: HashMap<Quality, SizeLimits>,
    /// The titles that were set.
    pub titles: HashMap<Quality, String>,
}

impl Here {
    /// The limits in effect.
    fn limits_of(&self, quality: Quality) -> SizeLimits {
        self.limits
            .get(&quality)
            .copied()
            .unwrap_or_else(|| quality.default_limits())
    }

    /// The title in effect.
    fn title_of(&self, quality: Quality) -> String {
        self.titles
            .get(&quality)
            .cloned()
            .unwrap_or_else(|| quality.name().into())
    }

    fn format_named(&self, name: &str) -> Option<&StoredFormat> {
        let key = name_key(name);
        self.formats
            .iter()
            .find(|f| name_key(&f.format.name) == key)
    }
}

// --- write ---------------------------------------------------------------------

/// The file of `formats`.
pub fn export_formats(formats: &[StoredFormat]) -> Value {
    let formats: Vec<&CustomFormat> = formats.iter().map(|f| &f.format).collect();
    json!({
        "kownip": FileKind::CustomFormats.key(),
        "version": VERSION,
        "formats": formats,
    })
}

/// The file of `profiles`. It names a format by its name, and carries the
/// formats the profiles score, from `formats`.
pub fn export_profiles(profiles: &[StoredProfile], formats: &[StoredFormat]) -> Value {
    let mut used: HashSet<&str> = HashSet::new();
    let named: Vec<Profile> = profiles
        .iter()
        .map(|p| {
            let mut profile = p.profile.clone();
            profile.scores.retain_mut(|score| {
                let Some(format) = formats.iter().find(|f| f.id == score.format) else {
                    return false;
                };
                used.insert(&format.id);
                score.format = format.format.name.trim().to_string();
                true
            });
            profile
        })
        .collect();
    let formats: Vec<&CustomFormat> = formats
        .iter()
        .filter(|f| used.contains(f.id.as_str()))
        .map(|f| &f.format)
        .collect();
    json!({
        "kownip": FileKind::QualityProfiles.key(),
        "version": VERSION,
        "profiles": named,
        "formats": formats,
    })
}

/// The file of every quality's limits and title in effect.
pub fn export_qualities(here: &Here) -> Value {
    let qualities: Vec<Value> = Quality::all()
        .map(|q| {
            let limits = here.limits_of(q);
            json!({
                "quality": q.key(),
                "title": here.title_of(q),
                "min": limits.min,
                "preferred": limits.preferred,
                "max": limits.max,
            })
        })
        .collect();
    json!({
        "kownip": FileKind::QualityDefinitions.key(),
        "version": VERSION,
        "qualities": qualities,
    })
}

// --- read ----------------------------------------------------------------------

/// Who wrote a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Writer {
    Kownip,
    Starr,
}

/// A file taken apart: its parts, not yet translated.
#[derive(Debug)]
struct Parts<'a> {
    writer: Writer,
    kind: FileKind,
    items: Vec<&'a Value>,
    /// The formats a kownip profile file carries.
    formats: Vec<&'a Value>,
}

/// Reads the text of a file that should hold `kind`. `app` is the app a
/// person says it is from; `None` finds it out.
pub fn read(
    kind: FileKind,
    text: &str,
    app: Option<App>,
    here: &Here,
) -> Result<Reading, ReadError> {
    let text = text.trim_start_matches('\u{feff}').trim();
    if text.is_empty() {
        return Err(ReadError::Empty);
    }
    let value: Value = serde_json::from_str(text).map_err(|e| ReadError::NotJson {
        line: e.line(),
        column: e.column(),
    })?;
    let parts = take_apart(&value)?;
    if parts.kind != kind {
        return Err(ReadError::WrongKind(parts.kind));
    }
    if parts.items.is_empty() {
        return Err(ReadError::Empty);
    }
    check_size(&parts)?;
    let mut patterns = Patterns::default();
    if parts.writer == Writer::Kownip {
        return Ok(own(&parts, here, &mut patterns));
    }
    if let Some(app) = app {
        return Ok(translate(&parts, app, here, &mut patterns));
    }
    let mut signs = Signs::default();
    for item in &parts.items {
        match kind {
            FileKind::CustomFormats => formats::signs(item, &mut signs),
            FileKind::QualityProfiles => profiles::signs(item, &mut signs),
            FileKind::QualityDefinitions => qualities::signs(item, &mut signs),
        }
    }
    match (signs.sonarr, signs.radarr) {
        (true, true) => Err(ReadError::MixedApps),
        (true, false) => Ok(translate(&parts, App::Sonarr, here, &mut patterns)),
        (false, true) => Ok(translate(&parts, App::Radarr, here, &mut patterns)),
        (false, false) => {
            // Ask only when the answer makes a difference.
            let mut sonarr = translate(&parts, App::Sonarr, here, &mut patterns);
            let mut radarr = translate(&parts, App::Radarr, here, &mut patterns);
            sonarr.app = None;
            radarr.app = None;
            if sonarr == radarr {
                Ok(sonarr)
            } else {
                Ok(Reading {
                    needs_app: true,
                    ..empty(kind)
                })
            }
        }
    }
}

fn empty(kind: FileKind) -> Reading {
    Reading {
        kind,
        app: None,
        needs_app: false,
        formats: Vec::new(),
        profiles: Vec::new(),
        qualities: Vec::new(),
        notes: Vec::new(),
    }
}

fn take_apart(value: &Value) -> Result<Parts<'_>, ReadError> {
    if let Some(kind) = value.get("kownip") {
        let kind = kind
            .as_str()
            .and_then(FileKind::from_key)
            .ok_or(ReadError::NewerVersion)?;
        match value.get("version").and_then(Value::as_u64) {
            Some(VERSION) => {}
            Some(v) if v > VERSION => return Err(ReadError::NewerVersion),
            _ => return Err(ReadError::UnknownShape),
        }
        let list = |key: &str| -> Result<Vec<&Value>, ReadError> {
            match value.get(key) {
                None => Ok(Vec::new()),
                Some(Value::Array(list)) => Ok(list.iter().collect()),
                Some(_) => Err(ReadError::UnknownShape),
            }
        };
        let (items, formats) = match kind {
            FileKind::CustomFormats => (list("formats")?, Vec::new()),
            FileKind::QualityProfiles => (list("profiles")?, list("formats")?),
            FileKind::QualityDefinitions => (list("qualities")?, Vec::new()),
        };
        return Ok(Parts {
            writer: Writer::Kownip,
            kind,
            items,
            formats,
        });
    }
    // One thing, or a list of things of one kind.
    let items: Vec<&Value> = match value {
        Value::Array(list) => list.iter().collect(),
        other => vec![other],
    };
    let Some(first) = items.first() else {
        return Err(ReadError::Empty);
    };
    let (writer, kind) = shape(first).ok_or(ReadError::UnknownShape)?;
    if items.iter().any(|i| shape(i) != Some((writer, kind))) {
        return Err(ReadError::UnknownShape);
    }
    // A guide writes the qualities as a list inside one object.
    let items = match first.get("qualities").and_then(Value::as_array) {
        Some(list) if kind == FileKind::QualityDefinitions && items.len() == 1 => {
            list.iter().collect()
        }
        _ => items,
    };
    Ok(Parts {
        writer,
        kind,
        items,
        formats: Vec::new(),
    })
}

/// Whose JSON it is, and of what, by the keys only that JSON has.
fn shape(value: &Value) -> Option<(Writer, FileKind)> {
    let map = value.as_object()?;
    let list = |key: &str| map.get(key).is_some_and(Value::is_array);
    if list("specifications") {
        return Some((Writer::Starr, FileKind::CustomFormats));
    }
    // A single format as kownip's API shows it.
    if list("conditions") {
        return Some((Writer::Kownip, FileKind::CustomFormats));
    }
    if list("items") && (map.contains_key("cutoff") || map.contains_key("upgradeAllowed")) {
        // A profile as kownip's API shows it names its formats by id, and an
        // id means nothing in another place.
        return (!map.contains_key("upgrade_allowed"))
            .then_some((Writer::Starr, FileKind::QualityProfiles));
    }
    let definition = map.contains_key("quality")
        && ["title", "weight", "minSize", "maxSize"]
            .iter()
            .any(|k| map.contains_key(*k));
    if definition || list("qualities") {
        return Some((Writer::Starr, FileKind::QualityDefinitions));
    }
    None
}

fn check_size(parts: &Parts) -> Result<(), ReadError> {
    let formats: Vec<&Value> = match parts.kind {
        FileKind::CustomFormats => parts.items.clone(),
        _ => parts.formats.clone(),
    };
    let conditions: usize = formats.iter().map(|f| formats::size(f)).sum();
    let most = match parts.kind {
        FileKind::CustomFormats => MAX_FORMATS,
        FileKind::QualityProfiles => MAX_PROFILES,
        FileKind::QualityDefinitions => MAX_QUALITIES,
    };
    if parts.items.len() > most || formats.len() > MAX_FORMATS || conditions > MAX_FILE_CONDITIONS {
        return Err(ReadError::TooMany);
    }
    Ok(())
}

fn own(parts: &Parts, here: &Here, patterns: &mut Patterns) -> Reading {
    let mut out = empty(parts.kind);
    let drafts = |values: &[&Value], patterns: &mut Patterns| {
        values
            .iter()
            .map(|v| formats::own(v, patterns))
            .collect::<Vec<_>>()
    };
    match parts.kind {
        FileKind::CustomFormats => {
            out.formats = place_formats(drafts(&parts.items, patterns), here);
        }
        FileKind::QualityProfiles => {
            out.formats = place_formats(drafts(&parts.formats, patterns), here);
            let drafts = parts
                .items
                .iter()
                .map(|v| profiles::own(v, &out.formats, here))
                .collect();
            out.profiles = place_profiles(drafts, here);
        }
        FileKind::QualityDefinitions => {
            (out.qualities, out.notes) = qualities::own(&parts.items, here);
        }
    }
    out
}

fn translate(parts: &Parts, app: App, here: &Here, patterns: &mut Patterns) -> Reading {
    let mut out = empty(parts.kind);
    out.app = Some(app);
    match parts.kind {
        FileKind::CustomFormats => {
            let drafts = parts
                .items
                .iter()
                .map(|v| formats::translate(v, app, patterns))
                .collect();
            out.formats = place_formats(drafts, here);
        }
        FileKind::QualityProfiles => {
            let drafts = parts
                .items
                .iter()
                .map(|v| profiles::translate(v, app, here))
                .collect();
            out.profiles = place_profiles(drafts, here);
        }
        FileKind::QualityDefinitions => {
            (out.qualities, out.notes) = qualities::translate(&parts.items, app, here);
        }
    }
    out
}

/// Compares the formats of a file with the ones here, and gives each a name
/// of its own.
fn place_formats(drafts: Vec<formats::Draft>, here: &Here) -> Vec<FormatDraft> {
    let mut taken: HashSet<String> = here
        .formats
        .iter()
        .map(|f| name_key(&f.format.name))
        .chain(drafts.iter().map(|d| name_key(&d.name)))
        .collect();
    let mut seen: HashSet<String> = HashSet::new();
    drafts
        .into_iter()
        .enumerate()
        .map(|(i, mut draft)| {
            let mut out = FormatDraft {
                key: format!("file:{}", i + 1),
                name: draft.name.clone(),
                state: FormatState::LeftOut,
                existing_id: None,
                guide_id: None,
                free_name: None,
                needs_choice: draft.choice,
                source: draft.source,
                format: None,
                notes: draft.notes,
            };
            let Some(format) = &mut draft.format else {
                return out;
            };
            if !seen.insert(name_key(&draft.name)) {
                // The file has the name twice.
                let free = free_name(&draft.name, &mut taken);
                out.notes.push(Note::new(
                    NoteCode::Renamed,
                    format!(
                        "The file has the name {} twice. This one is “{free}”.",
                        draft.name
                    ),
                ));
                format.name = free;
                out.state = FormatState::New;
            } else if let Some(stored) = here.format_named(&draft.name) {
                out.existing_id = Some(stored.id.clone());
                if formats::same_conditions(&stored.format, format) {
                    out.state = FormatState::Same;
                } else {
                    out.state = FormatState::Clash;
                    out.free_name = Some(free_name(&draft.name, &mut taken));
                }
            } else {
                out.state = FormatState::New;
            }
            out.format = draft.format;
            out
        })
        .collect()
}

/// Gives each profile of a file a name that is free. An import never
/// replaces a profile.
fn place_profiles(drafts: Vec<ProfileDraft>, here: &Here) -> Vec<ProfileDraft> {
    let mut taken: HashSet<String> = here.profile_names.iter().map(|n| name_key(n)).collect();
    let in_file: HashSet<String> = drafts.iter().map(|d| name_key(&d.name)).collect();
    drafts
        .into_iter()
        .map(|mut draft| {
            if let Some(profile) = &mut draft.profile {
                if !taken.insert(name_key(&profile.name)) {
                    let mut all: HashSet<String> = taken.union(&in_file).cloned().collect();
                    let free = free_name(&profile.name, &mut all);
                    taken.insert(name_key(&free));
                    draft.notes.push(Note::new(
                        NoteCode::Renamed,
                        format!(
                            "The name “{}” is taken. The new profile is “{free}”.",
                            profile.name
                        ),
                    ));
                    profile.name = free;
                }
            }
            draft
        })
        .collect()
}

/// The first of `name (2)`, `name (3)`, … that is not in `taken`; it is
/// taken after the call.
fn free_name(name: &str, taken: &mut HashSet<String>) -> String {
    (2..)
        .map(|n| format!("{} ({n})", name.trim()))
        .find(|candidate| taken.insert(name_key(candidate)))
        .expect("there is always a free number")
}

fn name_key(name: &str) -> String {
    name.trim().to_lowercase()
}

// --- values ----------------------------------------------------------------------

fn text_of(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_string)
}

/// A whole number, also one that is written as text or as `5.0`.
fn integer(value: &Value) -> Option<i64> {
    match value {
        Value::Number(n) => n.as_i64().or_else(|| {
            n.as_f64()
                .filter(|f| f.fract() == 0.0 && f.abs() < 1e15)
                .map(|f| f as i64)
        }),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// A number, also one that is written as text.
fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|v| v.is_finite())
}

/// The size limits an app writes under these keys, when it writes any. No
/// maximum and a maximum of 0 both mean none, like the preferred size; no
/// minimum means 0.
fn sizes_of(value: &Value, min: &str, preferred: &str, max: &str) -> Option<SizeLimits> {
    let map = value.as_object()?;
    if ![min, preferred, max].iter().any(|k| map.contains_key(*k)) {
        return None;
    }
    let bound = |key: &str| map.get(key).and_then(number).filter(|v| *v != 0.0);
    Some(SizeLimits {
        min: bound(min).unwrap_or(0.0),
        preferred: bound(preferred),
        max: bound(max),
    })
}

/// The quality an app means: by its name, or by its number when the file has
/// no name.
fn quality_of(value: &Value, app: App) -> Option<Quality> {
    match value {
        Value::String(name) => starr::quality_by_name(name),
        _ => match value.get("name").and_then(Value::as_str) {
            Some(name) => starr::quality_by_name(name),
            None => value
                .get("id")
                .and_then(integer)
                .and_then(|id| starr::quality_by_id(app, id)),
        },
    }
}

/// What to call a quality kownip does not have.
fn quality_label(value: &Value) -> String {
    let name = value.as_str().or_else(|| value.get("name")?.as_str());
    match (name, value.get("id").and_then(integer)) {
        (Some(name), _) => name.chars().take(60).collect(),
        (None, Some(id)) => format!("number {id}"),
        (None, None) => "with no name".into(),
    }
}

/// Notes the app when only one of them has the quality.
fn quality_signs(value: &Value, signs: &mut Signs) {
    match value
        .as_str()
        .or_else(|| value.get("name").and_then(Value::as_str))
    {
        Some(name) => {
            let (sonarr, radarr) = starr::quality_apps(name);
            signs.only(sonarr, radarr);
        }
        None => {
            if let Some(id) = value.get("id").and_then(integer) {
                signs.only(
                    starr::quality_by_id(App::Sonarr, id).is_some(),
                    starr::quality_by_id(App::Radarr, id).is_some(),
                );
            }
        }
    }
}
