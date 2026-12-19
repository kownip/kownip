//! Ready-made quality profiles of a public guide, with their custom formats,
//! scores and size limits.
//!
//! `presets/trash-guides.json` is a copy of the JSON of the TRaSH Guides at
//! one commit. It is part of the binary: nothing is fetched. A preset is read
//! like a file of the guides ([`super::read`]) into the same [`Reading`], so
//! one import stores both. It changes nothing until a person stores it.
//!
//! **One format for both apps.** The guide has the formats once for Sonarr and
//! once for Radarr. Two with one name that mean the same here are one format,
//! which presets for movies and for series share. Two that differ get an ending
//! of their own, "LQ (movies)" and "LQ (series)". The ending depends only on
//! the guide, so a name never depends on what was added first.
//!
//! **Origin.** A format or profile that was stored from a preset keeps an
//! [`Origin`]: from that, kownip knows it again under another name, and can say
//! that it was changed here or that the guide has a newer version. Neither
//! changes it.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use moss_release::{CustomFormat, FormatScore, Profile, QualitySize, SizeLimits, MAX_SCORE};

use super::formats::{self, Draft, Patterns};
use super::starr::App;
use super::{
    empty, free_name, integer, name_key, profiles, quality_of, sizes_of, text_of, FileKind,
    FormatDraft, FormatState, Here, ProfileDraft, Reading,
};
use crate::quality::{StoredFormat, StoredProfile};

const GUIDE: &str = include_str!("../../presets/trash-guides.json");

/// The score of the format that stands in for the language of a Radarr
/// profile: the guide's own score for "not this language".
const WRONG_LANGUAGE: i64 = -10_000;

/// Which guide something is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuideName {
    /// The TRaSH Guides.
    Trash,
}

/// The copy of the guide that this build has.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Source {
    /// Which guide.
    pub guide: GuideName,
    /// Its name for a person.
    pub name: String,
    /// Its site.
    pub url: &'static str,
    /// The commit of the copy.
    pub commit: String,
    /// The date of that commit, `2026-12-18`.
    pub date: String,
}

/// What a preset is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PresetKind {
    /// Movies (the guide's part for Radarr).
    Movies,
    /// Series (the guide's part for Sonarr).
    Series,
}

impl PresetKind {
    fn of(app: App) -> PresetKind {
        match app {
            App::Sonarr => PresetKind::Series,
            App::Radarr => PresetKind::Movies,
        }
    }

    /// `name` with the ending of the kind.
    fn ending(self, name: &str) -> String {
        match self {
            PresetKind::Movies => format!("{name} (movies)"),
            PresetKind::Series => format!("{name} (series)"),
        }
    }
}

/// A preset in the list of all.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Preset {
    /// Its id in the guide.
    pub id: String,
    /// What it is for.
    pub kind: PresetKind,
    /// The guide's group of profiles.
    pub group: String,
    /// Its name.
    pub name: String,
    /// The steps it accepts, best first.
    pub qualities: Vec<String>,
}

/// Formats a person takes or leaves together.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PresetGroup {
    /// Its name.
    pub name: String,
    /// What the guide says about it, as plain text.
    pub description: String,
    /// The guide takes it for this profile.
    pub default: bool,
    /// The keys of its formats.
    pub formats: Vec<String>,
    /// The keys of the formats the guide takes of it.
    pub picked: Vec<String>,
    /// Formats that have no score for this profile and are left out.
    pub unscored: usize,
}

/// What a preset holds, compared with this server. Nothing is stored.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PresetReading {
    /// The guide it is from.
    pub source: Source,
    /// What it is for.
    pub kind: PresetKind,
    /// One profile, with a score for each of the formats.
    pub reading: Reading,
    /// The formats that are not part of the profile itself.
    pub groups: Vec<PresetGroup>,
    /// Keys of formats of which a profile uses only one.
    pub exclusive: Vec<Vec<String>>,
    /// Formats of the profile itself with no score. They are left out.
    pub unscored: usize,
}

// --- where something came from ---------------------------------------------------

/// Where a stored format or profile came from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Origin {
    /// Which guide.
    guide: GuideName,
    /// The entry of the guide.
    id: String,
    /// The commit of the guide it was added from.
    commit: String,
    /// The date of that commit.
    date: String,
    /// The checksum of the entry as it was then.
    version: String,
    /// A profile: what was stored. A person leaves formats of a preset out, so
    /// it is not what the entry says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    added: Option<Profile>,
}

/// An [`Origin`] for a person.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OriginView {
    /// Which guide.
    pub guide: GuideName,
    /// The commit of the guide it was added from.
    pub commit: String,
    /// The date of that commit.
    pub date: String,
    /// It was changed here after that. A new name is no change.
    pub changed: bool,
    /// This build has another version of the entry.
    pub newer: bool,
}

impl Origin {
    /// What the database keeps.
    pub(crate) fn to_json(&self) -> String {
        serde_json::to_string(self).expect("an origin is JSON")
    }

    /// Reads [`Self::to_json`].
    pub(crate) fn read(json: Option<&str>) -> Result<Option<Origin>, serde_json::Error> {
        json.map(serde_json::from_str).transpose()
    }

    fn view(&self, changed: bool, now: Option<&str>) -> OriginView {
        OriginView {
            guide: self.guide,
            commit: self.commit.clone(),
            date: self.date.clone(),
            changed,
            newer: now.is_some_and(|version| version != self.version),
        }
    }
}

/// The checksum of what a format does: not of its name, the names of its
/// conditions or their order.
fn format_version(format: &CustomFormat) -> String {
    let mut text = formats::condition_keys(format).join("\n");
    text.push_str(if format.include_in_name { "\nname" } else { "" });
    checksum(&text)
}

fn checksum(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// `profile` without its name and without what has no effect.
fn plain(profile: &Profile) -> Profile {
    let mut out = profile.clone();
    out.name.clear();
    out.scores.retain(|s| s.score != 0);
    out.scores.sort_by(|a, b| a.format.cmp(&b.format));
    out.sizes.sort_by_key(|s| s.quality);
    out
}

// --- the guide -----------------------------------------------------------------------

/// A format of the guide for one app.
struct GuideFormat {
    raw: Value,
    draft: Draft,
    version: String,
    /// The same format in the other app's part, under its id there.
    twin: Option<String>,
}

struct Part {
    app: App,
    formats: HashMap<String, GuideFormat>,
    groups: Vec<Value>,
    profiles: HashMap<String, GuideProfile>,
    sizes: Vec<Value>,
    conflicts: Vec<Vec<String>>,
}

struct GuideProfile {
    raw: Value,
    /// The name it is stored under.
    name: String,
    version: String,
}

/// The guide, read once.
pub struct Guide {
    source: Source,
    presets: Vec<Preset>,
    parts: [Part; 2],
}

static READ: LazyLock<Guide> = LazyLock::new(|| Guide::read(GUIDE));

/// The guide of this build. The first call reads it, which takes a moment, so
/// it runs on a thread that may be busy.
pub async fn guide() -> &'static Guide {
    if let Some(guide) = LazyLock::get(&READ) {
        return guide;
    }
    crate::quality::blocking(|| &*READ).await
}

fn values<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn id_of(value: &Value) -> String {
    text_of(value.get("trash_id")).unwrap_or_default()
}

/// A switch the guide writes as `true` or as `"true"`.
fn on(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s == "true",
        _ => false,
    }
}

impl Guide {
    fn read(text: &str) -> Guide {
        let all: Value = serde_json::from_str(text).expect("the guide is JSON");
        let of_source = |key: &str| text_of(all["source"].get(key)).unwrap_or_default();
        let mut parts = [App::Radarr, App::Sonarr].map(|app| Part::read(&all[app.key()], app));
        let [movies, series] = &mut parts;
        pair_formats(movies, series);
        pair_profiles(movies, series);
        for part in &mut parts {
            part.stamp();
        }
        let mut guide = Guide {
            source: Source {
                guide: GuideName::Trash,
                name: of_source("name"),
                url: "https://trash-guides.info",
                commit: of_source("commit"),
                date: of_source("date"),
            },
            presets: Vec::new(),
            parts,
        };
        for part in &guide.parts {
            for group in values(&all[part.app.key()], "profile_groups") {
                let name = text_of(group.get("name")).unwrap_or_default();
                // Not a profile to use: the guide's authors test with it.
                if name == "TEST" {
                    continue;
                }
                let ids = group.get("profiles").and_then(Value::as_object);
                for id in ids.into_iter().flat_map(|m| m.values()) {
                    let Some(id) = id.as_str().filter(|id| part.profiles.contains_key(*id)) else {
                        continue;
                    };
                    guide.presets.push(part.listed(id, &name));
                }
            }
        }
        guide
    }

    /// The copy of the guide this is.
    pub fn source(&self) -> &Source {
        &self.source
    }

    /// Every preset, in the order of the guide.
    pub fn presets(&self) -> &[Preset] {
        &self.presets
    }

    fn format(&self, id: &str) -> Option<&GuideFormat> {
        self.parts.iter().find_map(|p| p.formats.get(id))
    }

    fn profile(&self, id: &str) -> Option<&GuideProfile> {
        self.parts.iter().find_map(|p| p.profiles.get(id))
    }

    fn origin(&self, id: &str, version: &str, added: Option<Profile>) -> Origin {
        Origin {
            guide: self.source.guide,
            id: id.to_string(),
            commit: self.source.commit.clone(),
            date: self.source.date.clone(),
            version: version.to_string(),
            added,
        }
    }

    /// The origin of a new format from the entry `id`. `None` when the guide
    /// has no such format.
    pub fn format_origin(&self, id: &str) -> Option<Origin> {
        Some(self.origin(id, &self.format(id)?.version, None))
    }

    /// The origin of the new `profile` from the entry `id`. `None` when the
    /// guide has no such profile.
    pub fn profile_origin(&self, id: &str, profile: &Profile) -> Option<Origin> {
        Some(self.origin(id, &self.profile(id)?.version, Some(plain(profile))))
    }

    /// Where the format came from, for a person.
    pub fn origin_of_format(&self, stored: &StoredFormat) -> Option<OriginView> {
        let origin = stored.origin.as_ref()?;
        let changed = format_version(&stored.format) != origin.version;
        let now = self.format(&origin.id).map(|f| f.version.as_str());
        Some(origin.view(changed, now))
    }

    /// Where the profile came from, for a person.
    pub fn origin_of_profile(&self, stored: &StoredProfile) -> Option<OriginView> {
        let origin = stored.origin.as_ref()?;
        let changed = origin.added.as_ref().map(plain) != Some(plain(&stored.profile));
        let now = self.profile(&origin.id).map(|p| p.version.as_str());
        Some(origin.view(changed, now))
    }

    /// What the preset `id` holds, compared with this server. `None` when
    /// there is no such preset.
    pub fn preset(&self, id: &str, here: &Here) -> Option<PresetReading> {
        self.presets.iter().find(|p| p.id == id)?;
        let part = self.parts.iter().find(|p| p.profiles.contains_key(id))?;
        let content = part.content(id);

        let mut taken: HashSet<String> = here
            .formats
            .iter()
            .map(|f| name_key(&f.format.name))
            .chain(
                content
                    .scores
                    .iter()
                    .map(|(id, _)| name_key(&part.formats[id].draft.name)),
            )
            .collect();
        let mut reading = empty(FileKind::QualityProfiles);
        reading.app = Some(part.app);
        reading.formats = content
            .scores
            .iter()
            .map(|(id, _)| self.place(id, &part.formats[id], here, &mut taken))
            .collect();
        let mut draft = part.profile(id);
        if let Some(profile) = &mut draft.profile {
            profile.scores = content
                .scores
                .iter()
                .map(|(id, score)| FormatScore {
                    format: key_of(id),
                    score: *score,
                })
                .collect();
        }
        reading.profiles = super::place_profiles(vec![draft], here);

        let keys = |ids: &[String]| ids.iter().map(|id| key_of(id)).collect::<Vec<_>>();
        let scored: HashSet<&String> = content.scores.iter().map(|(id, _)| id).collect();
        Some(PresetReading {
            source: self.source.clone(),
            kind: PresetKind::of(part.app),
            reading,
            groups: content
                .groups
                .into_iter()
                .map(|g| PresetGroup {
                    formats: keys(&g.formats),
                    picked: keys(&g.picked),
                    name: g.name,
                    description: g.description,
                    default: g.default,
                    unscored: g.unscored,
                })
                .collect(),
            exclusive: part
                .conflicts
                .iter()
                .map(|set| {
                    set.iter()
                        .filter(|id| scored.contains(id))
                        .map(|id| key_of(id))
                        .collect::<Vec<_>>()
                })
                .filter(|set| set.len() > 1)
                .collect(),
            unscored: content.unscored,
        })
    }

    /// One format of a preset, compared with the formats here.
    fn place(
        &self,
        id: &str,
        guide: &GuideFormat,
        here: &Here,
        taken: &mut HashSet<String>,
    ) -> FormatDraft {
        let draft = guide.draft.clone();
        let mut out = FormatDraft {
            key: key_of(id),
            name: draft.name.clone(),
            state: FormatState::LeftOut,
            existing_id: None,
            guide_id: Some(id.to_string()),
            free_name: None,
            needs_choice: draft.choice,
            source: draft.source,
            format: draft.format,
            notes: draft.notes,
        };
        let Some(format) = &out.format else {
            return out;
        };
        let from_it = |stored: &&StoredFormat| {
            stored
                .origin
                .as_ref()
                .is_some_and(|o| o.id == id || Some(&o.id) == guide.twin.as_ref())
        };
        let known = here.formats.iter().find(from_it);
        let (state, existing) = if let Some(stored) = known {
            let version = format_version(&stored.format);
            let state = if formats::same_conditions(&stored.format, format) {
                FormatState::Same
            } else if stored.origin.as_ref().is_some_and(|o| o.version == version) {
                FormatState::Older
            } else {
                FormatState::Changed
            };
            (state, Some(stored))
        } else if let Some(stored) = here.format_named(&draft.name) {
            if formats::same_conditions(&stored.format, format) {
                (FormatState::Same, Some(stored))
            } else {
                out.free_name = Some(free_name(&draft.name, taken));
                (FormatState::Clash, Some(stored))
            }
        } else {
            (FormatState::New, None)
        };
        out.state = state;
        out.existing_id = existing.map(|f| f.id.clone());
        out
    }
}

/// The key of a format in the reading of a preset.
fn key_of(id: &str) -> String {
    format!("guide:{id}")
}

/// Finds the formats that both parts have under one name. Those that mean the
/// same become twins; the others get the ending of their part.
fn pair_formats(movies: &mut Part, series: &mut Part) {
    let by_name: HashMap<String, String> = series
        .formats
        .iter()
        .map(|(id, f)| (name_key(&f.draft.name), id.clone()))
        .collect();
    for (id, movie) in &mut movies.formats {
        let Some(other) = by_name.get(&name_key(&movie.draft.name)) else {
            continue;
        };
        let show = series.formats.get_mut(other).expect("it is in the list");
        let same = match (&movie.draft.format, &show.draft.format) {
            (Some(a), Some(b)) => {
                formats::same_conditions(a, b) && a.include_in_name == b.include_in_name
            }
            _ => false,
        };
        if same {
            movie.twin = Some(other.clone());
            show.twin = Some(id.clone());
            // One format has one name, also when the parts write it
            // differently.
            let name = show.draft.name.clone();
            movie.rename(name);
        } else {
            movie.rename(PresetKind::Movies.ending(&movie.draft.name));
            show.rename(PresetKind::Series.ending(&show.draft.name));
        }
    }
}

/// Gives the profiles that both parts have under one name the ending of their
/// part.
fn pair_profiles(movies: &mut Part, series: &mut Part) {
    let names = |part: &Part| -> HashSet<String> {
        part.profiles.values().map(|p| name_key(&p.name)).collect()
    };
    let both: HashSet<String> = names(movies)
        .intersection(&names(series))
        .cloned()
        .collect();
    for (part, kind) in [(movies, PresetKind::Movies), (series, PresetKind::Series)] {
        for profile in part.profiles.values_mut() {
            if both.contains(&name_key(&profile.name)) {
                profile.name = kind.ending(&profile.name);
            }
        }
    }
}

impl GuideFormat {
    fn rename(&mut self, name: String) {
        if let Some(format) = &mut self.draft.format {
            format.name.clone_from(&name);
        }
        self.draft.name = name;
    }

    /// Its score in the score set `set`, when it has one.
    fn score(&self, set: Option<&str>) -> Option<i32> {
        let scores = self.raw.get("trash_scores")?;
        let score = set
            .and_then(|s| scores.get(s))
            .or_else(|| scores.get("default"))
            .and_then(integer)?;
        // A score of 0 is the same as none.
        (score != 0).then(|| clamp(score))
    }
}

fn clamp(score: i64) -> i32 {
    let most = i64::from(MAX_SCORE);
    score.clamp(-most, most) as i32
}

/// The formats of a preset by the guide's ids.
struct Content {
    /// Every format with its score: the profile's own, then those of the
    /// groups.
    scores: Vec<(String, i32)>,
    groups: Vec<ContentGroup>,
    unscored: usize,
}

struct ContentGroup {
    name: String,
    description: String,
    default: bool,
    formats: Vec<String>,
    picked: Vec<String>,
    unscored: usize,
}

impl Part {
    fn read(part: &Value, app: App) -> Part {
        // The guide is checked by a test and does not come from a person, so
        // its patterns are not built here.
        let mut patterns = Patterns::trusted();
        Part {
            app,
            formats: values(part, "formats")
                .map(|raw| {
                    let guide = GuideFormat {
                        raw: raw.clone(),
                        draft: formats::translate(raw, app, &mut patterns),
                        version: String::new(),
                        twin: None,
                    };
                    (id_of(raw), guide)
                })
                .collect(),
            groups: values(part, "format_groups").cloned().collect(),
            profiles: values(part, "profiles")
                .map(|raw| {
                    let name = text_of(raw.get("name")).unwrap_or_default();
                    let profile = GuideProfile {
                        raw: raw.clone(),
                        name: name.trim().to_string(),
                        version: String::new(),
                    };
                    (id_of(raw), profile)
                })
                .collect(),
            sizes: values(part, "sizes").cloned().collect(),
            conflicts: values(part, "conflicts")
                .map(|set| {
                    set.as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|id| id.as_str().map(str::to_string))
                        .collect()
                })
                .collect(),
        }
    }

    /// Works out the checksum of every entry.
    fn stamp(&mut self) {
        for format in self.formats.values_mut() {
            if let Some(own) = &format.draft.format {
                format.version = format_version(own);
            }
        }
        let versions: Vec<(String, String)> = self
            .profiles
            .keys()
            .map(|id| (id.clone(), self.profile_version(id)))
            .collect();
        for (id, version) in versions {
            if let Some(profile) = self.profiles.get_mut(&id) {
                profile.version = version;
            }
        }
    }

    /// The checksum of what the guide says about a profile: its steps, sizes
    /// and settings, and the formats with their scores and groups. Not the
    /// formats themselves, which have their own.
    fn profile_version(&self, id: &str) -> String {
        let raw = &self.profiles[id].raw;
        let mut text = String::new();
        for key in [
            "items",
            "cutoff",
            "upgradeAllowed",
            "minFormatScore",
            "cutoffFormatScore",
            "minUpgradeFormatScore",
            "language",
        ] {
            text.push_str(&format!("{key}={}\n", raw.get(key).unwrap_or(&Value::Null)));
        }
        if let Some(sizes) = self.sizes_of(id) {
            text.push_str(&format!("sizes={}\n", sizes["qualities"]));
        }
        let content = self.content(id);
        let mut scores = content.scores;
        scores.sort();
        text.push_str(&format!("scores={scores:?}\n"));
        for group in content.groups {
            let (mut formats, mut picked) = (group.formats, group.picked);
            formats.sort();
            picked.sort();
            text.push_str(&format!(
                "group={} {} {formats:?} {picked:?}\n",
                group.name, group.default
            ));
        }
        checksum(&text)
    }

    fn listed(&self, id: &str, group: &str) -> Preset {
        let profile = self.profile(id).profile;
        Preset {
            id: id.to_string(),
            kind: PresetKind::of(self.app),
            group: group.to_string(),
            name: text_of(self.profiles[id].raw.get("name")).unwrap_or_default(),
            qualities: profile
                .iter()
                .flat_map(|p| p.items.iter().rev())
                .filter(|item| item.allowed)
                .map(profiles::label)
                .collect(),
        }
    }

    /// The profile with its sizes and without scores, under its own name.
    fn profile(&self, id: &str) -> ProfileDraft {
        let GuideProfile { raw, name, .. } = &self.profiles[id];
        let mut raw = raw.clone();
        if let Some(map) = raw.as_object_mut() {
            map.insert("name".into(), name.as_str().into());
            // The formats and the language are in the scores of the preset.
            map.remove("formatItems");
            map.remove("language");
        }
        let mut draft = profiles::translate(&raw, self.app, &Here::default());
        draft.guide_id = Some(id.to_string());
        if let Some(profile) = &mut draft.profile {
            profile.sizes = self
                .sizes_of(id)
                .into_iter()
                .flat_map(|sizes| values(sizes, "qualities"))
                .filter_map(|size| {
                    Some(QualitySize {
                        quality: quality_of(size.get("quality")?, self.app)?,
                        limits: self.limits(sizes_of(size, "min", "preferred", "max")?),
                    })
                })
                .collect();
        }
        draft
    }

    /// The largest value of an app's slider means no limit.
    fn limits(&self, limits: SizeLimits) -> SizeLimits {
        let (preferred, max) = match self.app {
            App::Sonarr => (995.0, 1000.0),
            App::Radarr => (1999.0, 2000.0),
        };
        SizeLimits {
            min: limits.min,
            preferred: limits.preferred.filter(|v| *v < preferred),
            max: limits.max.filter(|v| *v < max),
        }
    }

    /// The size limits the guide gives to the profile. For Sonarr it names
    /// them in the profile. For Radarr the guide's pages say which ones go with
    /// which profile.
    fn sizes_of(&self, id: &str) -> Option<&Value> {
        let raw = &self.profiles[id].raw;
        match self.app {
            App::Sonarr => {
                let named = raw.get("trash_quality_definition")?.as_object()?;
                let wanted = named.values().next()?.as_str()?;
                self.sizes.iter().find(|s| id_of(s) == wanted)
            }
            App::Radarr => {
                let wanted = match raw.get("trash_score_set").and_then(Value::as_str) {
                    Some(set) if set.contains("anime") => "anime",
                    Some(set) if set.starts_with("sqp-1-") => "sqp-streaming",
                    Some(set) if set.starts_with("sqp-") => "sqp-uhd",
                    _ => "movie",
                };
                self.sizes
                    .iter()
                    .find(|s| s.get("type").and_then(Value::as_str) == Some(wanted))
            }
        }
    }

    /// The guide's format for "not in the language of the profile", which a
    /// Radarr profile says itself and a kownip profile cannot.
    fn wrong_language(&self, raw: &Value) -> Option<&str> {
        let name = match raw.get("language")?.as_str()? {
            "Any" => return None,
            language => format!("Language: Not {language}"),
        };
        let found = self
            .formats
            .iter()
            .find(|(_, f)| f.raw.get("name").and_then(Value::as_str) == Some(name.as_str()));
        found.map(|(id, _)| id.as_str())
    }

    /// The formats of the profile `id`, each in one place: the profile itself
    /// first, then the first group that has it.
    fn content(&self, id: &str) -> Content {
        let raw = &self.profiles[id].raw;
        let set = raw.get("trash_score_set").and_then(Value::as_str);
        let score = |id: &str| self.formats.get(id).map(|f| f.score(set));
        let mut scores: Vec<(String, i32)> = Vec::new();
        let mut placed: HashSet<String> = HashSet::new();
        let mut unscored = 0;
        if let Some(format) = self.wrong_language(raw) {
            placed.insert(format.to_string());
            scores.push((format.to_string(), clamp(WRONG_LANGUAGE)));
        }
        let own = raw.get("formatItems").and_then(Value::as_object);
        for format in own.into_iter().flat_map(|m| m.values()) {
            let Some(format) = format.as_str() else {
                continue;
            };
            let Some(score) = score(format) else {
                continue;
            };
            if !placed.insert(format.to_string()) {
                continue;
            }
            match score {
                Some(score) => scores.push((format.to_string(), score)),
                None => unscored += 1,
            }
        }
        let mut groups: Vec<ContentGroup> = Vec::new();
        for group in &self.groups {
            let included = group["quality_profiles"]["include"]
                .as_object()
                .is_some_and(|m| m.values().any(|p| p.as_str() == Some(id)));
            if !included {
                continue;
            }
            let mut out = ContentGroup {
                name: text_of(group.get("name")).unwrap_or_default(),
                description: plain_text(group.get("trash_description")),
                default: on(group.get("default")),
                formats: Vec::new(),
                picked: Vec::new(),
                unscored: 0,
            };
            for format in values(group, "custom_formats") {
                let id = id_of(format);
                let Some(score) = score(&id).filter(|_| !placed.contains(&id)) else {
                    continue;
                };
                let Some(score) = score else {
                    out.unscored += 1;
                    continue;
                };
                placed.insert(id.clone());
                scores.push((id.clone(), score));
                if on(format.get("required")) || on(format.get("default")) {
                    out.picked.push(id.clone());
                }
                out.formats.push(id);
            }
            if !out.formats.is_empty() {
                groups.push(out);
            }
        }
        Content {
            scores,
            groups,
            unscored,
        }
    }
}

/// A text of the guide without its HTML: a line break for `<br>`, and nothing
/// for any other tag.
fn plain_text(value: Option<&Value>) -> String {
    let text = text_of(value).unwrap_or_default();
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('>') else {
            rest = "";
            break;
        };
        let tag = rest[start + 1..start + end].to_ascii_lowercase();
        if tag.trim_end_matches(['/', ' ']) == "br" {
            out.push('\n');
        }
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    for (code, sign) in [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&nbsp;", " "),
        ("&amp;", "&"),
    ] {
        out = out.replace(code, sign);
    }
    out.trim().to_string()
}

#[cfg(test)]
#[path = "presets_tests.rs"]
mod tests;
