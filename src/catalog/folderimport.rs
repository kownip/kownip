//! What a folder is: one library or a media root holding libraries, and
//! whether it looks like films or shows. Port of
//! `internal/catalog/libraries/{detect,guess}.go`.
//!
//! It reads a bounded sample of the tree (child folders, and a level below
//! them), never file contents, and writes nothing.

use std::path::Path;

use crate::catalog::parse::{has_episode_marker, is_season_dir, is_video_file};
use crate::catalog::{KIND_MOVIES, KIND_SHOWS};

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
/// How many videos a folder holds before it reads as a show whose episodes
/// carry no markers, not a film in parts.
const MANY_FILES: usize = 4;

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

fn any_episode_marker(paths: &[String]) -> bool {
    paths.iter().any(|p| {
        Path::new(p)
            .file_name()
            .map(|name| has_episode_marker(&name.to_string_lossy()))
            .unwrap_or(false)
    })
}

fn base_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Classifies one child folder of the folder being guessed: shows, movies or
/// empty when it holds no video within two levels.
fn child_vote(dir: &str) -> &'static str {
    let d = read_dir(dir);
    for sub in &d.dirs {
        if is_season_dir(&base_name(sub)) {
            return KIND_SHOWS;
        }
    }
    if any_episode_marker(&d.videos) {
        return KIND_SHOWS;
    }
    let n = d.videos.len();
    if n >= MANY_FILES {
        return KIND_SHOWS;
    }
    if n > 0 {
        return KIND_MOVIES;
    }
    // No video here: folders within folders holding video is a show laid out
    // by something other than "Season N".
    for sub in evenly(&d.dirs, 5) {
        if !read_dir(&sub).videos.is_empty() {
            return KIND_SHOWS;
        }
    }
    ""
}

/// Whether `dir` looks like a folder of movies or of shows.
///
/// What it looks for, in order of strength: Season folders or episode-numbered
/// file names (S01E02, 1x02) mean shows; a child folder with a few video files
/// and nothing nested means a film; child folders only holding more folders
/// with video mean shows. Loose video files in `dir` itself count too: large
/// ones with no episode numbers are films.
pub fn guess_kind(dir: &str) -> KindGuess {
    let top = read_dir(dir);
    let (mut shows, mut movies, mut strong_shows) = (0.0f64, 0.0f64, 0.0f64);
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

    let files = evenly(&top.videos, MAX_SAMPLED_FILES);
    for f in &files {
        sampled += 1;
        if has_episode_marker(&base_name(f)) {
            shows += 1.0;
            strong_shows += 1.0;
            show_n += 1;
        } else {
            if std::fs::metadata(f)
                .map(|m| m.len() >= LARGE_FILE)
                .unwrap_or(false)
            {
                movies += 1.0;
            } else {
                movies += 0.5;
            }
            movie_n += 1;
        }
    }
    let file_votes = sampled;

    for sub in evenly(&top.dirs, MAX_SAMPLED_DIRS) {
        match child_vote(&sub) {
            KIND_SHOWS => {
                shows += 1.0;
                show_n += 1;
                sampled += 1;
                if has_strong_show_sign(&sub) {
                    strong_shows += 1.0;
                }
            }
            KIND_MOVIES => {
                movies += 1.0;
                movie_n += 1;
                sampled += 1;
            }
            _ => {}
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
    let (win, n) = (movies, movie_n);
    let (win, n) = if shows > movies {
        guess.kind = KIND_SHOWS.to_string();
        (shows, show_n)
    } else {
        (win, n)
    };
    let share = win / total;
    guess.confidence =
        if share >= 0.9 && (sampled >= 3 || (guess.kind == KIND_SHOWS && strong_shows > 0.0)) {
            CONFIDENCE_HIGH.to_string()
        } else if share >= 0.7 {
            CONFIDENCE_MEDIUM.to_string()
        } else {
            CONFIDENCE_LOW.to_string()
        };
    guess.reason = reason_for(&guess.kind, n, sampled, file_votes, share);
    guess
}

/// Whether a child folder shows shows by its names (a Season folder or an
/// episode marker) and not only by its shape.
fn has_strong_show_sign(dir: &str) -> bool {
    let d = read_dir(dir);
    d.dirs.iter().any(|sub| is_season_dir(&base_name(sub))) || any_episode_marker(&d.videos)
}

fn reason_for(kind: &str, n: usize, sampled: usize, file_votes: usize, share: f64) -> String {
    if file_votes > 0 && file_votes == sampled {
        if kind == KIND_SHOWS {
            return format!("{n} of {sampled} video files here are named like episodes (S01E02)");
        }
        return format!("{n} loose video files, mostly large, none named like episodes");
    }
    let mut what = "hold Season folders, episode numbers or nested folders of video";
    if kind == KIND_MOVIES {
        what = "hold only a few video files each (one folder per film)";
    }
    if share < 0.7 {
        return format!(
            "mixed: {n} of {sampled} sampled folders look like {kind}, but the rest do not"
        );
    }
    format!("{n} of {sampled} sampled folders {what}")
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

#[cfg(test)]
mod tests {
    use super::*;

    static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    struct TempDir {
        path: std::path::PathBuf,
    }

    impl TempDir {
        fn new() -> TempDir {
            let path = std::env::temp_dir().join(format!(
                "moss-import-{}-{}",
                std::process::id(),
                SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            TempDir {
                path: std::fs::canonicalize(&path).unwrap(),
            }
        }

        fn path(&self) -> String {
            self.path.to_string_lossy().into_owned()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    /// Makes files under `root`; a path ending in "/" is an empty folder.
    fn tree(root: &TempDir, size: u64, paths: &[&str]) {
        for path in paths {
            let full = root.path.join(path);
            if path.ends_with('/') {
                std::fs::create_dir_all(full).unwrap();
                continue;
            }
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            let file = std::fs::File::create(full).unwrap();
            file.set_len(size).unwrap();
        }
    }

    #[test]
    fn guess_kind() {
        let cases: &[(&str, u64, &[&str], &str, &str)] = &[
            (
                "radarr layout",
                1,
                &[
                    "12 Angry Men (1957)/12 Angry Men (1957).mkv",
                    "2012 (2009)/2012 (2009).mkv",
                    "Heat (1995)/Heat (1995).mkv",
                ],
                KIND_MOVIES,
                CONFIDENCE_HIGH,
            ),
            (
                "movie folder with extras",
                1,
                &[
                    "Alien (1979)/Alien (1979).mkv",
                    "Alien (1979)/Extras/making-of.mkv",
                    "Heat (1995)/Heat (1995).mkv",
                    "Se7en (1995)/Se7en (1995).mkv",
                ],
                KIND_MOVIES,
                CONFIDENCE_HIGH,
            ),
            (
                "sonarr layout",
                1,
                &[
                    "Lupin/Season 1/Lupin - S01E01.mkv",
                    "Lupin/Season 2/Lupin - S02E01.mkv",
                    "30 Rock/Season 1/30 Rock - S01E01.mkv",
                    "Dandivine/Season 1/Dandivine - 01.mkv",
                ],
                KIND_SHOWS,
                CONFIDENCE_HIGH,
            ),
            (
                "shows without season folders",
                1,
                &[
                    "Show A/Arc One/a.mkv",
                    "Show B/Arc One/b.mkv",
                    "Show C/Arc One/c.mkv",
                ],
                KIND_SHOWS,
                CONFIDENCE_HIGH,
            ),
            (
                "flat anime episodes",
                1,
                &[
                    "Show A/a1.mkv",
                    "Show A/a2.mkv",
                    "Show A/a3.mkv",
                    "Show A/a4.mkv",
                    "Show B/b1.mkv",
                    "Show B/b2.mkv",
                    "Show B/b3.mkv",
                    "Show B/b4.mkv",
                    "Show C/c1.mkv",
                    "Show C/c2.mkv",
                    "Show C/c3.mkv",
                    "Show C/c4.mkv",
                ],
                KIND_SHOWS,
                CONFIDENCE_HIGH,
            ),
            (
                "a single show folder",
                1,
                &["Season 1/e.mkv", "Season 2/e.mkv"],
                KIND_SHOWS,
                CONFIDENCE_HIGH,
            ),
            (
                "loose large files",
                LARGE_FILE,
                &["a.mkv", "b.mkv", "c.mp4"],
                KIND_MOVIES,
                CONFIDENCE_HIGH,
            ),
            (
                "loose episodes",
                1,
                &["x.S01E01.mkv", "x.S01E02.mkv", "x.S01E03.mkv"],
                KIND_SHOWS,
                CONFIDENCE_HIGH,
            ),
            (
                "mixed",
                1,
                &[
                    "Alien (1979)/a.mkv",
                    "Heat (1995)/h.mkv",
                    "Lupin/Season 1/l.mkv",
                    "Rome/Season 1/r.mkv",
                ],
                KIND_MOVIES,
                CONFIDENCE_LOW,
            ),
            (
                "hidden and non-video ignored",
                1,
                &[".trash/x.mkv", "notes.txt", "docs/readme.md"],
                "",
                "",
            ),
            ("empty", 1, &["empty/"], "", ""),
        ];
        for (name, size, paths, kind, confidence) in cases {
            let root = TempDir::new();
            tree(&root, *size, paths);
            let guess = super::guess_kind(&root.path());
            assert_eq!(guess.kind, *kind, "{name}: reason {:?}", guess.reason);
            if !confidence.is_empty() {
                assert_eq!(
                    guess.confidence, *confidence,
                    "{name}: reason {:?}",
                    guess.reason
                );
            }
            assert!(!guess.reason.is_empty(), "{name}: empty reason");
        }
    }

    #[test]
    fn guess_kind_unreadable() {
        let missing = format!("{}/missing", TempDir::new().path());
        assert_eq!(super::guess_kind(&missing).kind, "");
    }
}
