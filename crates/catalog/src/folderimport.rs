//! What a folder is: one library or a media root holding libraries, and
//! whether it looks like films or shows. Port of
//! `internal/catalog/libraries/{detect,guess}.go`.
//!
//! It reads a bounded sample of the tree (child folders, and a level below
//! them), never file contents, and writes nothing.

use std::path::Path;

use crate::parse::{episodes_in_folder, is_season_dir, is_video_file};
use crate::{KIND_MOVIES, KIND_SHOWS};

/// One library: a folder of films, or of shows.
pub const SHAPE_LIBRARY: &str = "library";
/// A media root: folders that are each a library (Movies, TV, Anime), like the
/// root of a Plex or Sonarr setup.
pub const SHAPE_COLLECTION: &str = "collection";
/// A folder with no video to go on.
pub const SHAPE_EMPTY: &str = "empty";

/// How sure a [`KindGuess`] is.
pub const CONFIDENCE_HIGH: &str = "high";
/// See [`CONFIDENCE_HIGH`].
pub const CONFIDENCE_MEDIUM: &str = "medium";
/// See [`CONFIDENCE_HIGH`].
pub const CONFIDENCE_LOW: &str = "low";

/// How many library-like folders make a media root.
const MIN_COLLECTION_CHILDREN: usize = 2;
/// How many child folders of a folder are looked into.
const MAX_SAMPLED_DIRS: usize = 40;
/// How many loose video files of a folder are sized.
const MAX_SAMPLED_FILES: usize = 12;
/// The size from which a lone video file reads as a film rather than an
/// episode.
const LARGE_FILE: u64 = 400 << 20;
/// The share of a folder's videos that must be episodes (see
/// [`episodes_in_folder`]) for the folder to be a show.
const EPISODE_SHARE: f64 = 0.6;
/// How many videos a folder of unmarked files may hold, each in a folder of its
/// own, and still read as films (a folder per film, or per clip).
const MAX_VIDEOS_PER_TITLE_FOLDER: usize = 3;
/// What a vote with a name behind it weighs, against one from shape alone.
const STRONG: f64 = 1.0;
const WEAK: f64 = 0.5;

/// Folder names that say "this is a library" on their own.
const LIBRARY_NAMES: [&str; 8] = [
    "movie",
    "film",
    "tv",
    "show",
    "series",
    "anime",
    "cartoon",
    "documentar",
];

fn name_hints_library(name: &str) -> bool {
    let lower = name.to_lowercase();
    LIBRARY_NAMES.iter().any(|word| lower.contains(word))
}

/// What [`guess_kind`] makes of a folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KindGuess {
    /// [`KIND_MOVIES`] or [`KIND_SHOWS`], or empty when the folder holds
    /// nothing to go on.
    pub kind: String,
    /// [`CONFIDENCE_HIGH`], [`CONFIDENCE_MEDIUM`] or [`CONFIDENCE_LOW`].
    pub confidence: String,
    /// What the guess rests on, for an admin to judge it.
    pub reason: String,
}

/// One folder's direct contents, hidden entries left out.
#[derive(Debug, Default)]
struct DirInfo {
    /// Full paths.
    dirs: Vec<String>,
    /// Full paths.
    videos: Vec<String>,
}

fn read_dir(dir: &str) -> DirInfo {
    let mut out = DirInfo::default();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty() || name.starts_with('.') {
            continue;
        }
        let full = Path::new(dir).join(&name).to_string_lossy().into_owned();
        let mut is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if entry.file_type().map(|t| t.is_symlink()).unwrap_or(false) {
            if let Ok(meta) = std::fs::metadata(&full) {
                is_dir = meta.is_dir();
            }
        }
        if is_dir {
            out.dirs.push(full);
        } else if is_video_file(&name) {
            out.videos.push(full);
        }
    }
    out.dirs.sort();
    out.videos.sort();
    out
}

/// At most `n` items spread across all of `items`.
fn evenly(items: &[String], n: usize) -> Vec<String> {
    if items.len() <= n {
        return items.to_vec();
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        out.push(items[i * items.len() / n].clone());
    }
    out
}

fn base_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// One folder's say on what the folder being guessed is.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Vote {
    /// Season folders or files named as episodes: only names can say shows.
    Shows,
    /// Every video carries its own year: a film each.
    MoviesStrong,
    /// Videos that are no episodes, with nothing more to say: films, clips or a
    /// box set. Shape alone never makes a show.
    MoviesWeak,
    /// No video within two levels.
    Unknown,
}

fn file_names(paths: &[String]) -> Vec<String> {
    paths.iter().map(|p| base_name(p)).collect()
}

/// How many of `videos` (full paths in the folder `dir`) are episodes: the
/// scanner's own test, [`episodes_in_folder`], over all of them. `root` is the
/// folder being guessed, which the scan would take as the library root.
fn placed_count(root: &str, dir: &str, videos: &[String]) -> usize {
    let rel = Path::new(dir)
        .strip_prefix(root)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    episodes_in_folder(&rel, &file_names(videos))
        .iter()
        .filter(|show| show.placed())
        .count()
}

fn is_mostly_episodes(placed: usize, total: usize) -> bool {
    total > 0 && placed as f64 >= EPISODE_SHARE * total as f64
}

/// Whether every one of `videos` carries a year in its name.
fn all_have_years(videos: &[String]) -> bool {
    !videos.is_empty()
        && videos
            .iter()
            .all(|v| crate::parse::film_year(&base_name(v)) != 0)
}

/// Classifies one child folder of the folder `root` being guessed.
///
/// Only names make a show: a Season folder, or files the scanner would take
/// as episodes. A folder that merely holds several videos, or folders that
/// each hold a video, is a pile of clips or of films as often as a show, and
/// the scan would drop every file of a show that numbers nothing.
fn child_vote(root: &str, dir: &str) -> Vote {
    let d = read_dir(dir);
    if d.dirs.iter().any(|sub| is_season_dir(&base_name(sub))) {
        return Vote::Shows;
    }
    if !d.videos.is_empty() {
        if is_mostly_episodes(placed_count(root, dir, &d.videos), d.videos.len()) {
            return Vote::Shows;
        }
        if all_have_years(&d.videos) {
            return Vote::MoviesStrong;
        }
        return Vote::MoviesWeak;
    }
    // No video here: look one level down. A season folder or a folder of
    // episodes inside is a show laid out in parts (`Show/Arc 1/...`); a few
    // videos each is a folder per film or per clip.
    let mut small = false;
    for sub in evenly(&d.dirs, 5) {
        let g = read_dir(&sub);
        if g.videos.is_empty() {
            continue;
        }
        if is_season_dir(&base_name(&sub))
            || is_mostly_episodes(placed_count(root, &sub, &g.videos), g.videos.len())
        {
            return Vote::Shows;
        }
        small = small || g.videos.len() <= MAX_VIDEOS_PER_TITLE_FOLDER;
    }
    if small {
        Vote::MoviesWeak
    } else {
        Vote::Unknown
    }
}

/// Whether `dir` looks like a folder of movies or of shows.
///
/// A Season folder, or files the scanner would take as episodes (S01E02,
/// 1x02, Episode 4, a run of `Show - 03`, the same test the scan uses), mean
/// shows. Nothing else does: folders of unnumbered video read as movies, with
/// less confidence when no year in the names backs it.
pub fn guess_kind(dir: &str) -> KindGuess {
    let top = read_dir(dir);
    // (weight, how much of it names rest on), per kind, and the votes.
    let (mut shows, mut movies) = (0.0f64, 0.0f64);
    let (mut shows_strong, mut movies_strong) = (0.0f64, 0.0f64);
    let (mut show_n, mut movie_n, mut sampled) = (0usize, 0usize, 0usize);

    for sub in &top.dirs {
        if is_season_dir(&base_name(sub)) {
            return KindGuess {
                kind: KIND_SHOWS.to_string(),
                confidence: CONFIDENCE_HIGH.to_string(),
                reason: "contains Season folders, so it is a single show".to_string(),
            };
        }
    }

    // The episode test needs the whole folder (a run), then the votes are a
    // sample of it.
    let episodes = episodes_in_folder("", &file_names(&top.videos));
    let picked: Vec<usize> = {
        let n = top.videos.len();
        if n <= MAX_SAMPLED_FILES {
            (0..n).collect()
        } else {
            (0..MAX_SAMPLED_FILES)
                .map(|i| i * n / MAX_SAMPLED_FILES)
                .collect()
        }
    };
    for i in picked {
        sampled += 1;
        if episodes[i].placed() {
            shows += STRONG;
            shows_strong += STRONG;
            show_n += 1;
        } else {
            let large = std::fs::metadata(&top.videos[i])
                .map(|m| m.len() >= LARGE_FILE)
                .unwrap_or(false);
            if large || all_have_years(std::slice::from_ref(&top.videos[i])) {
                movies += STRONG;
                movies_strong += STRONG;
            } else {
                movies += WEAK;
            }
            movie_n += 1;
        }
    }
    let file_votes = sampled;

    for sub in evenly(&top.dirs, MAX_SAMPLED_DIRS) {
        match child_vote(dir, &sub) {
            Vote::Shows => {
                shows += STRONG;
                shows_strong += STRONG;
                show_n += 1;
                sampled += 1;
            }
            Vote::MoviesStrong => {
                movies += STRONG;
                movies_strong += STRONG;
                movie_n += 1;
                sampled += 1;
            }
            Vote::MoviesWeak => {
                movies += WEAK;
                movie_n += 1;
                sampled += 1;
            }
            Vote::Unknown => {}
        }
    }

    let total = shows + movies;
    if total == 0.0 {
        return KindGuess {
            reason: "no video files found".to_string(),
            ..KindGuess::default()
        };
    }
    let mut guess = KindGuess {
        kind: KIND_MOVIES.to_string(),
        ..KindGuess::default()
    };
    let (mut win, mut strong, mut n) = (movies, movies_strong, movie_n);
    if shows > movies {
        guess.kind = KIND_SHOWS.to_string();
        (win, strong, n) = (shows, shows_strong, show_n);
    }
    let share = win / total;
    // High needs the names to back most of the winning votes, not shape.
    guess.confidence = if share >= 0.9 && sampled >= 3 && strong * 2.0 >= win {
        CONFIDENCE_HIGH.to_string()
    } else if share >= 0.7 && strong > 0.0 {
        CONFIDENCE_MEDIUM.to_string()
    } else {
        CONFIDENCE_LOW.to_string()
    };
    guess.reason = reason_for(&guess.kind, n, sampled, file_votes, share, strong > 0.0);
    guess
}

fn reason_for(
    kind: &str,
    n: usize,
    sampled: usize,
    file_votes: usize,
    share: f64,
    named: bool,
) -> String {
    if file_votes > 0 && file_votes == sampled {
        if kind == KIND_SHOWS {
            return format!("{n} of {sampled} video files here are named like episodes (S01E02)");
        }
        return format!("{n} loose video files, none named like episodes");
    }
    if share < 0.7 {
        return format!(
            "mixed: {n} of {sampled} sampled folders look like {kind}, but the rest do not"
        );
    }
    if kind == KIND_SHOWS {
        return format!(
            "{n} of {sampled} sampled folders hold Season folders or files named like episodes"
        );
    }
    if named {
        return format!("{n} of {sampled} sampled folders hold films named with a year");
    }
    format!("{n} of {sampled} sampled folders hold video that is not named like episodes")
}

/// Whether `dir` holds several folders that each look like a film or a show,
/// and is not itself a show or a film: a Movies or TV folder rather than one
/// title.
pub fn library_like(dir: &str) -> bool {
    let d = read_dir(dir);
    if !d.videos.is_empty() {
        return false;
    }
    if d.dirs.iter().any(|sub| is_season_dir(&base_name(sub))) {
        return false;
    }
    let n = evenly(&d.dirs, 8)
        .iter()
        .filter(|sub| !guess_kind(sub).kind.is_empty())
        .count();
    n >= 2
}

/// Whether `dir` is a single library or a media root holding libraries, along
/// with the guess for `dir` as a library.
pub fn detect_shape(dir: &str) -> (String, KindGuess) {
    let guess = guess_kind(dir);
    if guess.kind.is_empty() {
        return (SHAPE_EMPTY.to_string(), guess);
    }
    let top = read_dir(dir);
    if !top.videos.is_empty() {
        return (SHAPE_LIBRARY.to_string(), guess);
    }
    if top.dirs.iter().any(|sub| is_season_dir(&base_name(sub))) {
        return (SHAPE_LIBRARY.to_string(), guess);
    }
    let (mut with_video, mut like) = (0usize, 0usize);
    let mut hinted = false;
    for sub in evenly(&top.dirs, MAX_SAMPLED_DIRS) {
        let base = base_name(&sub);
        if base.starts_with('_') || guess_kind(&sub).kind.is_empty() {
            continue;
        }
        with_video += 1;
        if library_like(&sub) {
            like += 1;
            hinted = hinted || name_hints_library(&base);
        }
    }
    // A strict majority is enough: one odd folder (loose files, a stray extras
    // folder) must not turn a media root into a "library". The odd one is
    // offered unselected in the import, for the admin to decide.
    if like * 2 > with_video && (like >= MIN_COLLECTION_CHILDREN || hinted) {
        return (SHAPE_COLLECTION.to_string(), guess);
    }
    (SHAPE_LIBRARY.to_string(), guess)
}
