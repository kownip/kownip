//! The numbers Sonarr and Radarr use in their JSON, and what they mean in
//! kownip. The two apps use different numbers for the same thing, so every
//! table is asked with the app. The facts are from the apps' API; the
//! decisions are in `docs/importer.md` 5.

use serde::{Deserialize, Serialize};

use moss_release::{Modifier, Quality, ReleaseType, Source, LANGUAGES};

/// The app a file is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum App {
    /// Sonarr.
    Sonarr,
    /// Radarr.
    Radarr,
}

impl App {
    /// The name people know.
    pub fn name(self) -> &'static str {
        match self {
            App::Sonarr => "Sonarr",
            App::Radarr => "Radarr",
        }
    }

    /// The text key, as in the API.
    pub(super) fn key(self) -> &'static str {
        match self {
            App::Sonarr => "sonarr",
            App::Radarr => "radarr",
        }
    }
}

/// What the app calls the source of a quality, as kownip's source and
/// modifier: one row for each kind of quality the app can give a release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Cell {
    /// The app's source number.
    pub app_source: i64,
    /// The app's modifier number (Radarr; 0 for Sonarr).
    pub app_modifier: i64,
    /// What kownip reads from the same release.
    pub source: Source,
    /// What kownip reads from the same release.
    pub modifier: Modifier,
}

const fn cell(app_source: i64, app_modifier: i64, source: Source, modifier: Modifier) -> Cell {
    Cell {
        app_source,
        app_modifier,
        source,
        modifier,
    }
}

/// Sonarr gives a remux a source of its own ("Blu-ray raw", 7), and raw HD
/// television too (2). It has no modifier.
const SONARR_CELLS: [Cell; 9] = [
    cell(0, 0, Source::Unknown, Modifier::None),
    cell(1, 0, Source::Sdtv, Modifier::None),
    cell(1, 0, Source::Hdtv, Modifier::None),
    cell(2, 0, Source::Hdtv, Modifier::RawHd),
    cell(3, 0, Source::WebDl, Modifier::None),
    cell(4, 0, Source::WebRip, Modifier::None),
    cell(5, 0, Source::Dvd, Modifier::None),
    cell(6, 0, Source::Bluray, Modifier::None),
    cell(7, 0, Source::Bluray, Modifier::Remux),
];

/// Radarr's regional and screener copies are a DVD source with a modifier;
/// in kownip they are sources.
const RADARR_CELLS: [Cell; 15] = [
    cell(0, 0, Source::Unknown, Modifier::None),
    cell(1, 0, Source::Cam, Modifier::None),
    cell(2, 0, Source::Telesync, Modifier::None),
    cell(3, 0, Source::Telecine, Modifier::None),
    cell(4, 0, Source::Workprint, Modifier::None),
    cell(5, 0, Source::Dvd, Modifier::None),
    cell(5, REGIONAL, Source::Regional, Modifier::None),
    cell(5, SCREENER, Source::Screener, Modifier::None),
    cell(6, 0, Source::Sdtv, Modifier::None),
    cell(6, 0, Source::Hdtv, Modifier::None),
    cell(6, 3, Source::Hdtv, Modifier::RawHd),
    cell(7, 0, Source::WebDl, Modifier::None),
    cell(8, 0, Source::WebRip, Modifier::None),
    cell(9, 0, Source::Bluray, Modifier::None),
    cell(9, 4, Source::Bluray, Modifier::BrDisk),
];
const RADARR_REMUX: Cell = cell(9, 5, Source::Bluray, Modifier::Remux);

const REGIONAL: i64 = 1;
const SCREENER: i64 = 2;

/// The kinds of quality that decide whether a translated format means the
/// same: every one of the app, without Radarr's regional and screener
/// copies unless the format names them (`modifiers`). Radarr's DVD-R, a DVD
/// with the remux modifier, is not here: a format that tests for a remux
/// means a Blu-ray one.
pub(super) fn cells(app: App, modifiers: &[i64]) -> Vec<Cell> {
    match app {
        App::Sonarr => SONARR_CELLS.to_vec(),
        App::Radarr => RADARR_CELLS
            .into_iter()
            .chain([RADARR_REMUX])
            .filter(|c| {
                !matches!(c.app_modifier, REGIONAL | SCREENER)
                    || modifiers.contains(&c.app_modifier)
            })
            .collect(),
    }
}

/// One side of a [`Cell`]: what a condition tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Trait {
    /// The source.
    Source(Source),
    /// The modifier.
    Modifier(Modifier),
}

/// What the app's source number `value` means. Empty for a number the app
/// does not have.
pub(super) fn source(app: App, value: i64) -> Vec<Trait> {
    use Trait::{Modifier as M, Source as S};
    let one = |t: Trait| vec![t];
    match (app, value) {
        (_, 0) => one(S(Source::Unknown)),
        (App::Sonarr, 1) | (App::Radarr, 6) => vec![S(Source::Sdtv), S(Source::Hdtv)],
        (App::Sonarr, 2) => one(M(Modifier::RawHd)),
        (App::Sonarr, 3) | (App::Radarr, 7) => one(S(Source::WebDl)),
        (App::Sonarr, 4) | (App::Radarr, 8) => one(S(Source::WebRip)),
        (App::Sonarr, 5) | (App::Radarr, 5) => one(S(Source::Dvd)),
        (App::Sonarr, 6) | (App::Radarr, 9) => one(S(Source::Bluray)),
        (App::Sonarr, 7) => one(M(Modifier::Remux)),
        (App::Radarr, 1) => one(S(Source::Cam)),
        (App::Radarr, 2) => one(S(Source::Telesync)),
        (App::Radarr, 3) => one(S(Source::Telecine)),
        (App::Radarr, 4) => one(S(Source::Workprint)),
        _ => Vec::new(),
    }
}

/// What Radarr's quality modifier `value` means.
pub(super) fn modifier(value: i64) -> Option<Trait> {
    Some(match value {
        0 => Trait::Modifier(Modifier::None),
        REGIONAL => Trait::Source(Source::Regional),
        SCREENER => Trait::Source(Source::Screener),
        3 => Trait::Modifier(Modifier::RawHd),
        4 => Trait::Modifier(Modifier::BrDisk),
        5 => Trait::Modifier(Modifier::Remux),
        _ => return None,
    })
}

/// What the app calls the source number `value`.
pub(super) fn source_name(app: App, value: i64) -> &'static str {
    const SONARR: [&str; 8] = [
        "Unknown",
        "Television",
        "Television Raw",
        "Web",
        "WebRip",
        "DVD",
        "Bluray",
        "Bluray Raw",
    ];
    const RADARR: [&str; 10] = [
        "Unknown",
        "CAM",
        "Telesync",
        "Telecine",
        "Workprint",
        "DVD",
        "TV",
        "WEB-DL",
        "WEBRip",
        "Bluray",
    ];
    let names: &[&'static str] = match app {
        App::Sonarr => &SONARR,
        App::Radarr => &RADARR,
    };
    usize::try_from(value)
        .ok()
        .and_then(|v| names.get(v))
        .copied()
        .unwrap_or("?")
}

/// What Radarr calls the quality modifier `value`.
pub(super) fn modifier_name(value: i64) -> &'static str {
    const NAMES: [&str; 6] = ["None", "Regional", "Screener", "RawHD", "BRDISK", "Remux"];
    usize::try_from(value)
        .ok()
        .and_then(|v| NAMES.get(v))
        .copied()
        .unwrap_or("?")
}

/// The language numbers 0 to 25 are the same in both apps.
const LANGUAGES_BOTH: [&str; 26] = [
    "Unknown",
    "English",
    "French",
    "Spanish",
    "German",
    "Italian",
    "Danish",
    "Dutch",
    "Japanese",
    "Icelandic",
    "Chinese",
    "Russian",
    "Polish",
    "Vietnamese",
    "Swedish",
    "Norwegian",
    "Finnish",
    "Turkish",
    "Portuguese",
    "Flemish",
    "Greek",
    "Korean",
    "Hungarian",
    "Hebrew",
    "Lithuanian",
    "Czech",
];
/// Sonarr's languages from 26.
const LANGUAGES_SONARR: [&str; 28] = [
    "Arabic",
    "Hindi",
    "Bulgarian",
    "Malayalam",
    "Ukrainian",
    "Slovak",
    "Thai",
    "Portuguese (Brazil)",
    "Spanish (Latino)",
    "Romanian",
    "Latvian",
    "Persian",
    "Catalan",
    "Croatian",
    "Serbian",
    "Bosnian",
    "Estonian",
    "Tamil",
    "Indonesian",
    "Macedonian",
    "Slovenian",
    "Azerbaijani",
    "Uzbek",
    "Malay",
    "Urdu",
    "Romansh",
    "Georgian",
    "Irish",
];
/// Radarr's languages from 26.
const LANGUAGES_RADARR: [&str; 33] = [
    "Hindi",
    "Romanian",
    "Thai",
    "Bulgarian",
    "Portuguese (Brazil)",
    "Arabic",
    "Ukrainian",
    "Persian",
    "Bengali",
    "Slovak",
    "Latvian",
    "Spanish (Latino)",
    "Catalan",
    "Croatian",
    "Serbian",
    "Bosnian",
    "Estonian",
    "Tamil",
    "Indonesian",
    "Telugu",
    "Macedonian",
    "Slovenian",
    "Malayalam",
    "Kannada",
    "Albanian",
    "Afrikaans",
    "Marathi",
    "Tagalog",
    "Urdu",
    "Romansh",
    "Mongolian",
    "Georgian",
    "Irish",
];

/// What a language number means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Language {
    /// A language kownip reads from release names.
    Known(&'static str),
    /// A language of the app that kownip does not read from release names.
    Unread(&'static str),
    /// "Any" (Radarr) or "Original": not a language.
    Any,
    /// The language the title was made in.
    Original,
    /// Not a number of the app.
    Bad,
}

/// The language with the app's number `value`.
pub(super) fn language(app: App, value: i64) -> Language {
    if value == -2 {
        return Language::Original;
    }
    if value == -1 && app == App::Radarr {
        return Language::Any;
    }
    let Ok(at) = usize::try_from(value) else {
        return Language::Bad;
    };
    let own: &[&'static str] = match app {
        App::Sonarr => &LANGUAGES_SONARR,
        App::Radarr => &LANGUAGES_RADARR,
    };
    let name = LANGUAGES_BOTH
        .get(at)
        .or_else(|| own.get(at.wrapping_sub(LANGUAGES_BOTH.len())));
    match name {
        None => Language::Bad,
        Some(n) if LANGUAGES.contains(n) => Language::Known(n),
        Some(n) => Language::Unread(n),
    }
}

/// An indexer flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Flag {
    /// A flag kownip's indexers set.
    Known(&'static str),
    /// A flag of the app that kownip does not have, by the app's name.
    Missing(&'static str),
    /// Not a flag of the app.
    Bad,
}

/// The flag with the app's number `value`.
pub(super) fn flag(app: App, value: i64) -> Flag {
    use Flag::{Known, Missing};
    match (app, value) {
        (_, 1) => Known("freeleech"),
        (_, 2) => Known("halfleech"),
        (_, 4) => Known("doubleupload"),
        (App::Sonarr, 8) | (App::Radarr, 32) => Known("internal"),
        (App::Sonarr, 16) | (App::Radarr, 128) => Known("scene"),
        (App::Sonarr, 32) | (App::Radarr, 256) => Known("freeleech75"),
        (App::Sonarr, 64) | (App::Radarr, 512) => Known("freeleech25"),
        (App::Sonarr, 128) | (App::Radarr, 2048) => Known("nuked"),
        (App::Sonarr, 256) => Missing("Subtitles"),
        (App::Radarr, 8) => Missing("PTP golden"),
        (App::Radarr, 16) => Missing("PTP approved"),
        (App::Radarr, 64) => Missing("AHD internal"),
        (App::Radarr, 1024) => Missing("AHD user release"),
        _ => Flag::Bad,
    }
}

/// Sonarr's release type `value`. `None` for "unknown", for a pack of several
/// seasons (kownip has no type of its own for it) and for a number that is no
/// type.
pub(super) fn release_type(value: i64) -> Option<ReleaseType> {
    match value {
        1 => Some(ReleaseType::SingleEpisode),
        2 => Some(ReleaseType::MultiEpisode),
        3 => Some(ReleaseType::SeasonPack),
        _ => None,
    }
}

/// The qualities whose name in Sonarr is not kownip's. Radarr's names are
/// kownip's.
const SONARR_NAMES: [(&str, Quality); 2] = [
    ("Bluray-1080p Remux", Quality::Remux1080p),
    ("Bluray-2160p Remux", Quality::Remux2160p),
];

/// The quality an app calls `name`.
pub(super) fn quality_by_name(name: &str) -> Option<Quality> {
    let name = name.trim();
    Quality::all()
        .find(|q| q.name().eq_ignore_ascii_case(name))
        .or_else(|| {
            SONARR_NAMES
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(name))
                .map(|(_, q)| *q)
        })
}

/// Whether Sonarr and whether Radarr has a quality of this name.
pub(super) fn quality_apps(name: &str) -> (bool, bool) {
    use Quality::*;
    let name = name.trim();
    if SONARR_NAMES
        .iter()
        .any(|(n, _)| n.eq_ignore_ascii_case(name))
    {
        return (true, false);
    }
    match quality_by_name(name) {
        None => (false, false),
        Some(
            Remux1080p | Remux2160p | BrDisk | DvdR | Workprint | Cam | Telesync | Telecine
            | DvdScr | Regional,
        ) => (false, true),
        Some(_) => (true, true),
    }
}

/// The quality with the app's number `id`.
pub(super) fn quality_by_id(app: App, id: i64) -> Option<Quality> {
    use Quality::*;
    Some(match (app, id) {
        (_, 0) => Unknown,
        (_, 1) => Sdtv,
        (_, 2) => Dvd,
        (_, 3) => WebDl1080p,
        (_, 4) => Hdtv720p,
        (_, 5) => WebDl720p,
        (_, 6) => Bluray720p,
        (_, 7) => Bluray1080p,
        (_, 8) => WebDl480p,
        (_, 9) => Hdtv1080p,
        (_, 10) => RawHd,
        (_, 12) => WebRip480p,
        (_, 14) => WebRip720p,
        (_, 15) => WebRip1080p,
        (_, 16) => Hdtv2160p,
        (_, 17) => WebRip2160p,
        (_, 18) => WebDl2160p,
        (_, 19) => Bluray2160p,
        (App::Sonarr, 13) | (App::Radarr, 20) => Bluray480p,
        (App::Sonarr, 22) | (App::Radarr, 21) => Bluray576p,
        (App::Sonarr, 20) | (App::Radarr, 30) => Remux1080p,
        (App::Sonarr, 21) | (App::Radarr, 31) => Remux2160p,
        (App::Radarr, 22) => BrDisk,
        (App::Radarr, 23) => DvdR,
        (App::Radarr, 24) => Workprint,
        (App::Radarr, 25) => Cam,
        (App::Radarr, 26) => Telesync,
        (App::Radarr, 27) => Telecine,
        (App::Radarr, 28) => DvdScr,
        (App::Radarr, 29) => Regional,
        _ => return None,
    })
}

/// What in a file only one of the apps can have written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Signs {
    /// Something only Sonarr writes.
    pub sonarr: bool,
    /// Something only Radarr writes.
    pub radarr: bool,
}

impl Signs {
    /// Notes a sign of `app`.
    pub fn add(&mut self, app: App) {
        match app {
            App::Sonarr => self.sonarr = true,
            App::Radarr => self.radarr = true,
        }
    }

    /// Notes the app when only one of them has a meaning for a number.
    pub fn only(&mut self, sonarr: bool, radarr: bool) {
        match (sonarr, radarr) {
            (true, false) => self.add(App::Sonarr),
            (false, true) => self.add(App::Radarr),
            _ => {}
        }
    }
}
