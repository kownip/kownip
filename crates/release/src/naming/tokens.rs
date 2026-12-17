//! Token handlers that movie and episode files share (quality, MediaInfo,
//! custom formats, Radarr's edition tags) and the list of known tokens per
//! format kind.

use std::sync::LazyLock;

use regex::Regex;

use super::clean::blank;
use super::media;
use super::pattern::{Flavour, Tok};
use super::{FileInfo, FormatKind, QualityName};

/// Quality tokens (S-FNB:646-656, 1105-1128; R-FNB:344-363, 624-642). No
/// quality renders `""` (Radarr's rule; Sonarr would throw). `anime` turns a
/// revision above 1 into `v2` instead of `Proper` (Sonarr anime series).
pub(crate) fn quality_token(key: &str, q: Option<&QualityName>, anime: bool) -> Option<String> {
    if !key.starts_with("quality") {
        return None;
    }
    let Some(q) = q else {
        return Some(String::new());
    };
    let proper = if q.version > 1 {
        if anime {
            format!("v{}", q.version)
        } else {
            "Proper".to_string()
        }
    } else {
        String::new()
    };
    let real = if q.real > 0 { "REAL" } else { "" };
    Some(match key {
        "qualityfull" => format!("{} {} {}", q.title, proper, real),
        "qualitytitle" => q.title.clone(),
        "qualityproper" => proper,
        "qualityreal" => real.to_string(),
        _ => String::new(),
    })
}

/// `GetSceneOrFileName`: the scene name, else the current file name.
fn scene_or_file_name(f: &FileInfo) -> &str {
    match (&f.scene_name, &f.original_filename) {
        (Some(s), _) if !blank(s) => s,
        (_, Some(o)) if !blank(o) => o,
        _ => "",
    }
}

/// MediaInfo tokens (S-FNB:665-708, R-FNB:372-418). Without media facts every
/// one renders `""`. `{MediaInfo 3D}` exists only in Radarr.
pub(crate) fn mediainfo_token(t: &Tok, f: &FileInfo, flavour: Flavour) -> Option<String> {
    if !t.key.starts_with("mediainfo") {
        return None;
    }
    let Some(m) = f.media.as_ref() else {
        return Some(String::new());
    };
    let scene = scene_or_file_name(f);
    let video = || media::video_codec(m, scene, flavour);
    let audio = || media::audio_codec(m);
    let audio_langs = |filter| media::languages_token(&m.audio_languages, filter, true, flavour);
    let subs = |filter| media::languages_token(&m.subtitle_languages, filter, false, flavour);
    Some(match &t.key["mediainfo".len()..] {
        "video" | "videocodec" => video(),
        "videobitdepth" => media::bit_depth(m),
        "audio" | "audiocodec" => audio(),
        "audiochannels" => media::audio_channels(m),
        "audiolanguages" => audio_langs(t.custom),
        "audiolanguagesall" => media::languages_token(&m.audio_languages, t.custom, false, flavour),
        "subtitlelanguages" | "subtitlelanguagesall" => subs(t.custom),
        "simple" => format!("{} {}", video(), audio()),
        "full" => format!(
            "{} {}{} {}",
            video(),
            audio(),
            audio_langs(t.custom),
            subs(t.custom)
        ),
        "3d" if flavour == Flavour::Radarr && m.multi_view => "3D".to_string(),
        "videodynamicrange" => media::dynamic_range(m).to_string(),
        "videodynamicrangetype" => media::dynamic_range_type(m, flavour).to_string(),
        _ => String::new(),
    })
}

/// `{Custom Formats}` and `{Custom Format:Name}` (S-FNB:710-759). The names
/// are already limited to formats flagged for renaming. A modifier names
/// formats ignoring case and the spaces around each name, as
/// [`Config::format_refs`](super::Config::format_refs) reads them.
pub(crate) fn custom_format_token(t: &Tok, f: &FileInfo) -> Option<String> {
    let listed =
        |list: &str, name: &str| list.split(',').any(|n| n.trim().eq_ignore_ascii_case(name));
    match t.key.as_str() {
        "customformats" => {
            let names = &f.custom_formats;
            let picked: Vec<&str> = match t.custom {
                Some(filter) if filter.starts_with('-') => names
                    .iter()
                    .map(String::as_str)
                    .filter(|n| !listed(&filter[1..], n))
                    .collect(),
                Some(filter) => names
                    .iter()
                    .map(String::as_str)
                    .filter(|n| listed(filter, n))
                    .collect(),
                None => names.iter().map(String::as_str).collect(),
            };
            Some(picked.join(" "))
        }
        "customformat" => Some(match t.custom {
            Some(name) => f
                .custom_formats
                .iter()
                .find(|n| n.eq_ignore_ascii_case(name.trim()))
                .cloned()
                .unwrap_or_default(),
            None => String::new(),
        }),
        _ => None,
    }
}

static ORDINAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)((?:\b|_)\d{1,3}(?:st|th|rd|nd|mm)(?:\b|_))").unwrap());
static SPECIAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)((?:\b|_)(?:IMAX|3D|SDR|HDR|DV)(?:\b|_))").unwrap());

/// .NET `TextInfo.ToTitleCase` on lower-case input: the first letter of each
/// word is upper-cased. Digits and marks belong to a word, an apostrophe does
/// not end one, every other non-letter does.
fn to_title_case(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        if !c.is_alphabetic() {
            out.push(c);
            continue;
        }
        out.extend(c.to_uppercase());
        while i < chars.len() {
            let c = chars[i];
            let in_word = c.is_alphanumeric()
                || c == '\''
                || unicode_normalization::char::is_combining_mark(c);
            if !in_word {
                break;
            }
            out.push(c);
            i += 1;
        }
    }
    out
}

/// `GetEditionToken` (R-FNB:532-540): title case, ordinals lower-cased,
/// IMAX/3D/SDR/HDR/DV upper-cased.
pub(crate) fn edition_token(edition: &str) -> String {
    let t = to_title_case(&edition.to_lowercase());
    let t = ORDINAL.replace_all(&t, |c: &regex::Captures| c[1].to_lowercase());
    SPECIAL
        .replace_all(&t, |c: &regex::Captures| c[1].to_uppercase())
        .into_owned()
}

const SERIES: &[&str] = &[
    "Series Title",
    "Series CleanTitle",
    "Series TitleYear",
    "Series CleanTitleYear",
    "Series TitleWithoutYear",
    "Series CleanTitleWithoutYear",
    "Series TitleThe",
    "Series CleanTitleThe",
    "Series TitleTheYear",
    "Series CleanTitleTheYear",
    "Series TitleTheWithoutYear",
    "Series CleanTitleTheWithoutYear",
    "Series TitleFirstCharacter",
    "Series Year",
    "ImdbId",
    "TvdbId",
    "TvMazeId",
    "TmdbId",
];

const SEASON: &[&str] = &["Season", "Season Title", "Season CleanTitle"];

const FILE: &[&str] = &[
    "Quality Full",
    "Quality Title",
    "Quality Proper",
    "Quality Real",
    "Original Title",
    "Original Filename",
    "Release Group",
    "Release Hash",
    "Custom Formats",
    "Custom Format",
    "MediaInfo Video",
    "MediaInfo VideoCodec",
    "MediaInfo VideoBitDepth",
    "MediaInfo Audio",
    "MediaInfo AudioCodec",
    "MediaInfo AudioChannels",
    "MediaInfo AudioLanguages",
    "MediaInfo AudioLanguagesAll",
    "MediaInfo SubtitleLanguages",
    "MediaInfo SubtitleLanguagesAll",
    "MediaInfo Simple",
    "MediaInfo Full",
    "MediaInfo VideoDynamicRange",
    "MediaInfo VideoDynamicRangeType",
];

const EPISODE: &[&str] = &[
    "Season",
    "Episode",
    "Absolute",
    "Air Date",
    "Episode Title",
    "Episode CleanTitle",
];

const MOVIE: &[&str] = &[
    "Movie Title",
    "Movie CleanTitle",
    "Movie TitleThe",
    "Movie CleanTitleThe",
    "Movie TitleFirstCharacter",
    "Movie OriginalTitle",
    "Movie CleanOriginalTitle",
    "Movie Certification",
    "Movie Collection",
    "Movie CollectionThe",
    "Movie CleanCollectionThe",
    "Release Year",
    "ImdbId",
    "TmdbId",
];

const MOVIE_FILE_ONLY: &[&str] = &["Edition Tags", "MediaInfo 3D"];

fn build(parts: &[&[&'static str]]) -> Vec<&'static str> {
    parts.iter().flat_map(|p| p.iter().copied()).collect()
}

static MOVIE_FILE_LIST: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| build(&[MOVIE, FILE, MOVIE_FILE_ONLY]));
static EPISODE_FILE_LIST: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| build(&[SERIES, EPISODE, FILE]));
static SEASON_FOLDER_LIST: LazyLock<Vec<&'static str>> = LazyLock::new(|| build(&[SERIES, SEASON]));

/// The tokens a format kind can use, in display form.
pub(crate) fn known(kind: FormatKind) -> &'static [&'static str] {
    match kind {
        FormatKind::MovieFile => &MOVIE_FILE_LIST,
        FormatKind::MovieFolder => MOVIE,
        FormatKind::EpisodeFile => &EPISODE_FILE_LIST,
        FormatKind::SeriesFolder => SERIES,
        FormatKind::SeasonFolder => &SEASON_FOLDER_LIST,
    }
}
