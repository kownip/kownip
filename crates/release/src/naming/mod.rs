//! File and folder names built exactly like Sonarr (episodes, series and
//! season folders) and Radarr (movie files and folders).
//!
//! Pure code: plain data in, `String` out. No I/O, clock or database.
//!
//! One engine, two flavours chosen by the format being rendered:
//!
//! - **Movie formats** use Radarr's rules: the outer `{imdb-…}` and
//!   `{edition-…}` tag, `|` allowed in modifiers, no `{{` escape, empty path
//!   segments dropped, Original Title/Filename fall back to the current file
//!   name only when the pattern has exactly one token, default release group
//!   [`Config::movie_default_group`] (`Radarr`).
//! - **Episode, series and season formats** use Sonarr's rules: `{{`/`}}`
//!   escapes with two-pass rendering, the episode title cut to fit the byte
//!   budget, multi-episode styles, absolute numbers, daily and anime format
//!   selection, default release group [`Config::episode_default_group`]
//!   (`Sonarr`).
//!
//! The behaviour follows `docs/file-naming-parity.md` and the C# it cites
//! (`reference/{sonarr,radarr}/src/NzbDrone.Core/Organizer/FileNameBuilder.cs`).
//! An unknown token renders `""` as in both apps; [`Config::validate`]
//! additionally refuses it (see there).

mod clean;
mod episode;
pub mod folder;
mod format_refs;
mod media;
mod movie;
mod pattern;
mod tokens;
mod validate;

#[cfg(test)]
mod clean_tests;
#[cfg(test)]
mod episode_tests;
#[cfg(test)]
mod format_refs_props;
#[cfg(test)]
mod format_refs_tests;
#[cfg(test)]
mod media_tests;
#[cfg(test)]
mod movie_media_tests;
#[cfg(test)]
mod movie_tests;
#[cfg(test)]
mod pattern_tests;
#[cfg(test)]
mod season_tests;
#[cfg(test)]
mod series_tests;
#[cfg(test)]
mod validate_tests;

pub use clean::{
    clean_file_name, clean_title, clean_title_the, clean_title_the_year, title_first_character,
    title_the, title_without_year, title_year,
};
pub use format_refs::{nameable, FormatRef};
pub use validate::Violation;

use pattern::{Flavour, SONARR_TOKEN};
use serde::{Deserialize, Serialize};

/// How a `:` in a token value is replaced (`ColonReplacementFormat`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColonFormat {
    /// Removed (0).
    Delete,
    /// `-` (1).
    Dash,
    /// ` -` (2).
    SpaceDash,
    /// ` - ` (3).
    SpaceDashSpace,
    /// `: ` becomes ` - `, then `:` becomes `-` (4, the default).
    #[default]
    Smart,
    /// The user's string (5, Sonarr only; applied to movie formats too here).
    Custom(String),
}

impl ColonFormat {
    /// The apps' numeric value (0..=5).
    pub fn code(&self) -> u8 {
        match self {
            Self::Delete => 0,
            Self::Dash => 1,
            Self::SpaceDash => 2,
            Self::SpaceDashSpace => 3,
            Self::Smart => 4,
            Self::Custom(_) => 5,
        }
    }

    /// From the apps' numeric value; `custom` is used for 5.
    pub fn from_code(code: u8, custom: &str) -> Option<Self> {
        Some(match code {
            0 => Self::Delete,
            1 => Self::Dash,
            2 => Self::SpaceDash,
            3 => Self::SpaceDashSpace,
            4 => Self::Smart,
            5 => Self::Custom(custom.to_string()),
            _ => return None,
        })
    }
}

/// How several episodes in one file are numbered (Sonarr `MultiEpisodeStyle`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MultiEpisodeStyle {
    /// `S01E01-02-03` (0).
    Extend,
    /// `S01E01 - S01E02 - S01E03` (1).
    Duplicate,
    /// `S01E01E02E03` (2).
    Repeat,
    /// `S01E01-E02-E03` (3).
    Scene,
    /// `S01E01-03` (4).
    Range,
    /// `S01E01-E03` (5, the default).
    #[default]
    PrefixedRange,
}

impl MultiEpisodeStyle {
    /// The numeric value (0..=5).
    pub fn code(self) -> u8 {
        self as u8
    }

    /// The C# cast: an out-of-range value takes the `default:` (Extend) arm.
    pub fn from_code_lossy(code: u8) -> Self {
        Self::try_from(code).unwrap_or(Self::Extend)
    }
}

impl TryFrom<u8> for MultiEpisodeStyle {
    type Error = u8;

    fn try_from(v: u8) -> Result<Self, u8> {
        Ok(match v {
            0 => Self::Extend,
            1 => Self::Duplicate,
            2 => Self::Repeat,
            3 => Self::Scene,
            4 => Self::Range,
            5 => Self::PrefixedRange,
            other => return Err(other),
        })
    }
}

/// Sonarr `SeriesTypes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SeriesKind {
    #[default]
    Standard,
    Daily,
    Anime,
}

/// The naming settings. [`Default`] holds the Sonarr and Radarr defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Replace illegal characters (on) or remove them (off).
    pub replace_illegal: bool,
    pub colon: ColonFormat,
    pub multi_episode: MultiEpisodeStyle,
    pub movie_file: String,
    pub movie_folder: String,
    pub standard_episode: String,
    pub daily_episode: String,
    pub anime_episode: String,
    pub series_folder: String,
    pub season_folder: String,
    pub specials_folder: String,
    /// What a bare `{Release Group}` renders in movie formats when the file
    /// has no group. Radarr writes `Radarr`; moss may set its own value.
    pub movie_default_group: String,
    /// The same for episode formats. Sonarr writes `Sonarr`.
    pub episode_default_group: String,
}

impl Default for Config {
    fn default() -> Self {
        let standard =
            "{Series Title} - S{season:00}E{episode:00} - {Episode Title} {Quality Full}";
        Self {
            replace_illegal: true,
            colon: ColonFormat::Smart,
            multi_episode: MultiEpisodeStyle::PrefixedRange,
            movie_file: "{Movie Title} ({Release Year}) {Quality Full}".into(),
            movie_folder: "{Movie Title} ({Release Year})".into(),
            standard_episode: standard.into(),
            daily_episode: "{Series Title} - {Air-Date} - {Episode Title} {Quality Full}".into(),
            anime_episode: standard.into(),
            series_folder: "{Series Title}".into(),
            season_folder: "Season {season}".into(),
            specials_folder: "Specials".into(),
            movie_default_group: "Radarr".into(),
            episode_default_group: "Sonarr".into(),
        }
    }
}

/// A movie as the movie tokens need it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MovieInfo {
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<u16>,
    pub imdb: Option<String>,
    pub tmdb: Option<u32>,
    pub collection: Option<String>,
    pub certification: Option<String>,
    /// (ISO 639-1 code, optionally with a country such as `pt-BR`; title).
    pub translations: Vec<(String, String)>,
}

/// A series as the series tokens need it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SeriesInfo {
    pub title: String,
    pub year: Option<u16>,
    pub imdb: Option<String>,
    pub tvdb: Option<u32>,
    pub tvmaze: Option<u32>,
    pub tmdb: Option<u32>,
    pub kind: SeriesKind,
}

/// One episode in the file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EpisodeInfo {
    pub season: u32,
    pub number: u32,
    pub absolute: Option<u32>,
    /// `yyyy-mm-dd`.
    pub air_date: Option<String>,
    pub title: String,
}

/// The file's quality.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QualityName {
    /// The quality title (the Sizes tab title, else the quality name).
    pub title: String,
    /// Revision version: 1 = none, 2 or more = proper/repack.
    pub version: u8,
    /// Revision `Real` count.
    pub real: u8,
    /// Render a revision as `v2` instead of `Proper` even when the series is
    /// not anime. An anime series always does (Sonarr); movies never do.
    pub anime: bool,
}

/// What the probe found in the file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaFacts {
    /// Probe codec name: `h264`, `hevc`, `av1`, `mpeg2video`...
    pub video_codec: Option<String>,
    pub video_codec_id: Option<String>,
    pub bit_depth: Option<u8>,
    /// Free text as the probe reports it: `Dolby Vision / HDR10`, `HDR10+`...
    pub hdr_format: Option<String>,
    /// More than one view (3D).
    pub multi_view: bool,
    pub audio_codec: Option<String>,
    pub audio_codec_id: Option<String>,
    pub audio_profile: Option<String>,
    /// Channel count of the primary audio stream.
    pub audio_channels: Option<u8>,
    /// ISO 639-1/2/3 codes or names as stored, one per stream.
    pub audio_languages: Vec<String>,
    pub subtitle_languages: Vec<String>,
}

/// The file being named.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileInfo {
    pub quality: Option<QualityName>,
    pub release_group: Option<String>,
    /// The original release name.
    pub scene_name: Option<String>,
    /// The current base name, without extension.
    pub original_filename: Option<String>,
    pub edition: Option<String>,
    pub media: Option<MediaFacts>,
    /// Names of the matching custom formats flagged include-when-renaming.
    pub custom_formats: Vec<String>,
    /// With the dot (`.mkv`); used for the episode-title byte budget only.
    pub extension: String,
    /// Sonarr's `Id == 0`: a file not yet imported, so Original Title and
    /// Original Filename fall back to the current name.
    pub is_new: bool,
}

/// Path length limits in bytes (`LongPathSupport`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_path: usize,
    pub max_name: usize,
}

impl Default for Limits {
    /// Linux and long-path Windows.
    fn default() -> Self {
        Self {
            max_path: 4096,
            max_name: 255,
        }
    }
}

impl Limits {
    /// Windows without long-path support.
    pub fn windows() -> Self {
        Self {
            max_path: 259,
            max_name: 255,
        }
    }
}

/// Why an episode name could not be built.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NameError {
    #[error("no episodes given")]
    NoEpisodes,
    /// `NamingFormatException`; the value is `Standard`, `Daily` or `Anime`.
    #[error("{0} episode format cannot be empty")]
    EmptyFormat(&'static str),
}

/// Which format a string is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FormatKind {
    MovieFile,
    MovieFolder,
    EpisodeFile,
    SeriesFolder,
    /// Season and specials folders.
    SeasonFolder,
}

impl FormatKind {
    pub(crate) fn flavour(self) -> Flavour {
        match self {
            Self::MovieFile | Self::MovieFolder => Flavour::Radarr,
            _ => Flavour::Sonarr,
        }
    }
}

/// One token found in a format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenRef {
    /// The whole match, braces included (`{Series.Title:30}`).
    pub text: String,
    /// The token name as written (`Series.Title`).
    pub name: String,
    /// The display name of the handler it reaches, if any (`Series Title`).
    pub canonical: Option<&'static str>,
    pub modifier: Option<String>,
    pub prefix: String,
    pub suffix: String,
    /// Byte offset of the match in the format.
    pub offset: usize,
}

/// A format the token grammar cannot read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FormatError {
    /// A `{` or `}` that is neither an escape nor part of a token. Sonarr
    /// renders it literally; the importer may still want to know.
    #[error("unmatched brace at byte {0}")]
    StrayBrace(usize),
}

/// The tokens a format kind knows, in display form (`Series Title`).
pub fn known_tokens(kind: FormatKind) -> &'static [&'static str] {
    tokens::known(kind)
}

/// Finds the handler a token name reaches under a kind.
pub(crate) fn canonical(kind: FormatKind, name: &str) -> Option<&'static str> {
    let key = pattern::simplify(name);
    known_tokens(kind)
        .iter()
        .copied()
        .find(|k| pattern::simplify(k) == key)
}

/// Reads the tokens of a format with Sonarr's grammar (escapes skipped). A
/// stray brace is an error. `canonical` is filled against every kind.
pub fn parse_tokens(format: &str) -> Result<Vec<TokenRef>, FormatError> {
    let mut out = Vec::new();
    let mut last = 0;
    for c in SONARR_TOKEN.captures_iter(format) {
        let m = c.get(0).unwrap();
        if let Some(i) = format[last..m.start()].find(['{', '}']) {
            return Err(FormatError::StrayBrace(last + i));
        }
        last = m.end();
        if c.name("escaped").is_some() {
            continue;
        }
        out.push(token_ref(&c, None));
    }
    if let Some(i) = format[last..].find(['{', '}']) {
        return Err(FormatError::StrayBrace(last + i));
    }
    Ok(out)
}

/// Reads the tokens of a format with the grammar of its kind. Movie formats
/// may hold literal braces (`{{tmdb-{TmdbId}}}`), so they never error.
pub fn parse_tokens_in(format: &str, kind: FormatKind) -> Result<Vec<TokenRef>, FormatError> {
    if kind.flavour() == Flavour::Sonarr {
        let mut refs = parse_tokens(format)?;
        for r in &mut refs {
            r.canonical = canonical(kind, &r.name);
        }
        return Ok(refs);
    }
    Ok(pattern::token_matches(format, Flavour::Radarr)
        .iter()
        .map(|c| token_ref(c, Some(kind)))
        .collect())
}

fn token_ref(c: &regex::Captures, kind: Option<FormatKind>) -> TokenRef {
    let m = c.get(0).unwrap();
    let get = |n: &str| c.name(n).map_or("", |m| m.as_str()).to_string();
    let name = get("token");
    let canonical = match kind {
        Some(k) => canonical(k, &name),
        None => [
            FormatKind::EpisodeFile,
            FormatKind::SeasonFolder,
            FormatKind::MovieFile,
        ]
        .iter()
        .find_map(|k| canonical(*k, &name)),
    };
    TokenRef {
        text: m.as_str().to_string(),
        canonical,
        modifier: c.name("custom").map(|m| m.as_str().to_string()),
        prefix: get("prefix"),
        suffix: get("suffix"),
        offset: m.start(),
        name,
    }
}
