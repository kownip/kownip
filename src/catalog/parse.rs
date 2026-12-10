//! The default naming formats: what a path relative to a library root says
//! about the movie or show it holds. Port of `internal/catalog/scan/parse.go`.

use std::sync::OnceLock;

use regex::Regex;

/// What the default naming format yields for one movie file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedMovie {
    /// The title.
    pub title: String,
    /// The release year; 0 when the name carries none.
    pub year: i64,
    /// The edition, e.g. `Director's Cut`; empty when none.
    pub edition: String,
}

impl ParsedMovie {
    /// The key that groups files of the same movie.
    pub fn key(&self) -> String {
        format!("{}|{}", self.title.to_lowercase(), self.year)
    }
}

/// One episode of a series.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EpisodeRef {
    /// The season number.
    pub season: i64,
    /// The episode number.
    pub number: i64,
}

/// What the default show naming format yields for one file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedShow {
    /// The series title.
    pub title: String,
    /// The series year; 0 unknown.
    pub year: i64,
    /// The episodes the file covers, ordered; empty when it carries no marker.
    pub episodes: Vec<EpisodeRef>,
}

impl ParsedShow {
    /// The key that groups files of the same series.
    pub fn key(&self) -> String {
        format!("{}|{}", self.title.to_lowercase(), self.year)
    }
}

/// Lowercases a title and drops a leading article.
pub fn sort_title(title: &str) -> String {
    let t = title.trim().to_lowercase();
    for article in ["the ", "a ", "an "] {
        if let Some(rest) = t.strip_prefix(article) {
            if !rest.is_empty() {
                return rest.to_string();
            }
        }
    }
    t
}

// Every pattern below is a literal, so `Regex::new` cannot fail here in
// practice: a typo would fail the ported Go parse tests on the first run, and
// each expect names its pattern for that case.
fn edition_tag() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s*\{edition-([^}]+)\}").expect("edition regex"))
}

/// `Title (2021)` optionally followed by ` - Edition`.
fn paren_year() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(.*?)\s*\(((?:18|19|20|21)\d{2})\)\s*(?:-\s*(.+))?$").expect("paren year")
    })
}

/// Scene style: `Title.2021.1080p...` or `Title 2021 ...`.
fn scene_year() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(.+?)[. _]((?:19|20)\d{2})(?:[. _]|$)").expect("scene year"))
}

fn spaces() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s+").expect("spaces"))
}

/// `S01E02`, optionally followed by more episodes: `E03`, `-E03`.
fn season_episodes() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\bS(\d{1,2})E(\d{1,4})((?:-?E\d{1,4})*)").expect("season episodes")
    })
}

fn extra_episode() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)-?E(\d{1,4})").expect("extra episode"))
}

/// `1x02`.
fn cross_episode() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\b(\d{1,2})x(\d{1,4})\b").expect("cross episode"))
}

/// A trailing year in a dot- or space-separated name: `Show.Name.2020`.
fn trailing_year() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(.+?)[. _]((?:19|20)\d{2})$").expect("trailing year"))
}

/// Folder names that carry a season but no series title.
fn season_dir() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^(?:season[ ._-]*\d{1,2}|s\d{1,2}|specials?|series[ ._-]*\d{1,2})$")
            .expect("season dir")
    })
}

/// Go's `path.Base`.
pub(crate) fn path_base(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".to_string();
    }
    match trimmed.rfind('/') {
        Some(i) => trimmed[i + 1..].to_string(),
        None => trimmed.to_string(),
    }
}

/// Go's `path.Ext`.
pub(crate) fn path_ext(path: &str) -> String {
    let base = path_base(path);
    match base.rfind('.') {
        Some(i) => base[i..].to_string(),
        None => String::new(),
    }
}

/// Go's `path.Dir`.
pub(crate) fn path_dir(path: &str) -> String {
    match path.rfind('/') {
        Some(0) => "/".to_string(),
        Some(i) => clean_path(&path[..i]),
        None => ".".to_string(),
    }
}

/// Go's `path.Clean` for the shapes the scanner sees.
fn clean_path(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let rooted = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if matches!(parts.last(), Some(&last) if last != "..") {
                    parts.pop();
                } else if !rooted {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join("/");
    if rooted {
        format!("/{joined}")
    } else if joined.is_empty() {
        ".".to_string()
    } else {
        joined
    }
}

/// Go's `path.Join`.
pub(crate) fn path_join(rel: &str, name: &str) -> String {
    if rel.is_empty() {
        return name.to_string();
    }
    format!("{rel}/{name}")
}

/// Applies the default naming format to a path relative to the library root.
pub fn parse_movie(rel: &str) -> ParsedMovie {
    let rel = rel.replace('\\', "/");
    let stem = strip_ext(&path_base(&rel));

    let p = parse_name(&stem);
    if p.year == 0 {
        let dir = path_base(&path_dir(&rel));
        if dir != "." && dir != "/" {
            let d = parse_name(&dir);
            if d.year != 0 {
                return ParsedMovie {
                    title: d.title,
                    year: d.year,
                    edition: first_non_empty(&p.edition, &d.edition),
                };
            }
        }
    }
    p
}

fn strip_ext(name: &str) -> String {
    let ext = path_ext(name);
    if ext.is_empty() {
        name.to_string()
    } else {
        name[..name.len() - ext.len()].to_string()
    }
}

/// Applies the default show naming format to a path relative to the root.
pub fn parse_show(rel: &str) -> ParsedShow {
    let rel = rel.replace('\\', "/");
    let stem = strip_ext(&path_base(&rel));

    let mut episodes: Vec<EpisodeRef> = Vec::new();
    let (mut title, mut year) = if let Some(m) = season_episodes().captures(&stem) {
        // Cannot fail: group 0 is the whole match, and a match always has it.
        let whole = m.get(0).expect("match has group 0");
        let (t, y) = split_title_year(&stem[..whole.start()]);
        let season: i64 = m[1].parse().unwrap_or(0);
        let number: i64 = m[2].parse().unwrap_or(0);
        episodes.push(EpisodeRef { season, number });
        if let Some(extra) = m.get(3) {
            for tail in extra_episode().captures_iter(extra.as_str()) {
                let n: i64 = tail[1].parse().unwrap_or(0);
                episodes.push(EpisodeRef { season, number: n });
            }
        }
        (t, y)
    } else if let Some(m) = cross_episode().captures(&stem) {
        // Cannot fail: group 0 is the whole match.
        let whole = m.get(0).expect("match has group 0");
        let (t, y) = split_title_year(&stem[..whole.start()]);
        let season: i64 = m[1].parse().unwrap_or(0);
        let number: i64 = m[2].parse().unwrap_or(0);
        episodes.push(EpisodeRef { season, number });
        (t, y)
    } else {
        // No episode marker: keep the title and year the movie parser would
        // find, leaving episodes empty for the caller to skip.
        let movie = parse_name(&stem);
        (movie.title, movie.year)
    };

    let (dir_title, dir_year) = show_dir_hints(&rel);
    if title.is_empty() {
        title = dir_title;
    }
    if year == 0 {
        year = dir_year;
    }
    ParsedShow {
        title: tidy_title(&title),
        year,
        episodes,
    }
}

/// Separates a title from a trailing `(2020)` or `.2020`.
fn split_title_year(s: &str) -> (String, i64) {
    let s = s
        .trim()
        .trim_matches(|c| c == ' ' || c == '-' || c == '.' || c == '_');
    if s.is_empty() {
        return (String::new(), 0);
    }
    if let Some(m) = paren_year().captures(s) {
        let year = m[2].parse().unwrap_or(0);
        return (m[1].trim().to_string(), year);
    }
    if let Some(m) = trailing_year().captures(s) {
        let year = m[2].parse().unwrap_or(0);
        return (m[1].trim().to_string(), year);
    }
    (s.to_string(), 0)
}

/// The series title and year from the folders above the file, skipping season
/// folders. The nearest folder wins.
/// The show folder of the episode file at `rel` (relative to the library
/// root): its nearest folder that is not a season folder, looking up as far
/// as [`show_dir_hints`] does. `None` for a file at the root or under season
/// folders only.
pub fn show_folder(rel: &str) -> Option<String> {
    let rel = rel.replace('\\', "/");
    let mut dir = path_dir(&rel);
    for _ in 0..3 {
        let base = path_base(&dir);
        if base == "." || base == "/" || base.is_empty() {
            return None;
        }
        if !season_dir().is_match(&base) {
            return Some(dir);
        }
        let parent = path_dir(&dir);
        if parent == dir {
            return None;
        }
        dir = parent;
    }
    None
}

fn show_dir_hints(rel: &str) -> (String, i64) {
    let mut title = String::new();
    let mut year = 0;
    let mut dir = path_dir(rel);
    for _ in 0..3 {
        let base = path_base(&dir);
        if base == "." || base == "/" || base.is_empty() {
            break;
        }
        if !season_dir().is_match(&base) {
            let (t, y) = split_title_year(&base);
            if title.is_empty() {
                title = t;
            }
            if year == 0 {
                year = y;
            }
        }
        let parent = path_dir(&dir);
        if parent == dir {
            break;
        }
        dir = parent;
    }
    (title, year)
}

fn parse_name(name: &str) -> ParsedMovie {
    let mut edition = String::new();
    let mut name = name.to_string();
    if let Some(m) = edition_tag().captures(&name) {
        edition = m[1].trim().to_string();
        name = edition_tag().replace_all(&name, "").into_owned();
    }
    let name = name.trim();
    if let Some(m) = paren_year().captures(name) {
        let year = m[2].parse().unwrap_or(0);
        return ParsedMovie {
            title: tidy_title(&m[1]),
            year,
            edition: first_non_empty(&edition, m.get(3).map(|g| g.as_str()).unwrap_or("")),
        };
    }
    if let Some(m) = scene_year().captures(name) {
        let year = m[2].parse().unwrap_or(0);
        return ParsedMovie {
            title: tidy_title(&m[1]),
            year,
            edition,
        };
    }
    ParsedMovie {
        title: tidy_title(name),
        year: 0,
        edition,
    }
}

/// Turns dot- or underscore-separated names into spaced titles.
fn tidy_title(s: &str) -> String {
    let s = if s.contains(' ') {
        s.to_string()
    } else {
        s.replace(['.', '_'], " ")
    };
    spaces().replace_all(s.trim(), " ").into_owned()
}

fn first_non_empty(a: &str, b: &str) -> String {
    if a.is_empty() {
        b.to_string()
    } else {
        a.to_string()
    }
}

fn video_exts() -> &'static [&'static str] {
    &[
        ".mkv",
        ".mp4",
        ".m4v",
        ".webm",
        ".mov",
        ".avi",
        ".ts",
        ".m2ts",
        // An on-demand file's marker (storage::stream).
        ".kownip-stream",
    ]
}

/// Whether `name` has a video extension and is not hidden.
pub fn is_video_file(name: &str) -> bool {
    let base = path_base(name);
    !base.starts_with('.') && video_exts().contains(&path_ext(&base).to_lowercase().as_str())
}

/// Whether `name` is a season folder (`Season 1`, `S02`, `Specials`).
pub fn is_season_dir(name: &str) -> bool {
    season_dir().is_match(name)
}

/// Whether `name` carries an episode number the show parser reads.
pub fn has_episode_marker(name: &str) -> bool {
    season_episodes().is_match(name) || cross_episode().is_match(name)
}

#[cfg(test)]
mod tests;
