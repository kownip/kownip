//! Import: put a finished download into its library under the name the
//! naming engine gives it, then ask for a scan.
//!
//! The file is hardlinked when the download and the library are on one file
//! system (a torrent keeps seeding from the same bytes). Otherwise a torrent
//! is copied (the client still seeds the original) and a Usenet download is
//! moved.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::admin::naming::store::Store as NamingStore;
use crate::admin::quality::store::Store as QualityStore;
use crate::naming::{EpisodeInfo, FileInfo, Limits, MovieInfo, QualityName, SeriesInfo};
use crate::release::{parse, Episodes, Protocol};

/// Video file extensions an import takes.
pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mkv", "mp4", "m4v", "avi", "mov", "wmv", "webm", "ts", "m2ts", "mpg", "mpeg",
];

/// A file under this size whose name says `sample` is a sample.
const SAMPLE_MAX_BYTES: u64 = 300 * 1024 * 1024;

/// What a grab is for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Target {
    /// A film.
    Movie {
        /// The library it goes into.
        library_id: String,
        /// Its title.
        title: String,
        #[serde(default)]
        year: Option<u16>,
        #[serde(default)]
        imdb_id: Option<String>,
        #[serde(default)]
        tmdb_id: Option<u32>,
        /// The title folder under the library root a request picked; `None`
        /// takes the naming engine's folder.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder: Option<String>,
        /// Tags a request adds to the title's tags (the indexer and client
        /// rule), before the title is in the library.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tags: Vec<String>,
        /// The download client a request pinned; `None` picks by the tag
        /// rule and priority.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_id: Option<String>,
    },
    /// Episodes of one season of a show (none listed: the whole season).
    Episode {
        /// The library it goes into.
        library_id: String,
        /// The show's title.
        title: String,
        #[serde(default)]
        year: Option<u16>,
        #[serde(default)]
        imdb_id: Option<String>,
        #[serde(default)]
        tmdb_id: Option<u32>,
        #[serde(default)]
        tvdb_id: Option<u32>,
        /// The season.
        season: u32,
        /// The episodes wanted; empty takes every episode of the season.
        #[serde(default)]
        episodes: Vec<TargetEpisode>,
        /// The title folder under the library root a request picked; `None`
        /// takes the naming engine's folder.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder: Option<String>,
        /// Tags a request adds to the title's tags (the indexer and client
        /// rule), before the title is in the library.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tags: Vec<String>,
        /// The download client a request pinned; `None` picks by the tag
        /// rule and priority.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_id: Option<String>,
    },
}

/// One wanted episode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetEpisode {
    /// The number in the season.
    pub number: u32,
    /// Its season when that is not the target's: a regroup that spread the
    /// grab's episodes over seasons sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub season: Option<u32>,
    /// Its title, for the file name.
    #[serde(default)]
    pub title: String,
    /// The absolute number (anime), when the grab knew it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absolute: Option<u32>,
    /// Its season and number in the series' other episode order, when the
    /// grab knew them: a file may name the episode that way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt: Option<[u32; 2]>,
}

impl Target {
    /// The library it goes into.
    pub fn library_id(&self) -> &str {
        match self {
            Target::Movie { library_id, .. } | Target::Episode { library_id, .. } => library_id,
        }
    }

    /// The folder a request picked, if any.
    pub fn folder(&self) -> Option<&str> {
        match self {
            Target::Movie { folder, .. } | Target::Episode { folder, .. } => folder.as_deref(),
        }
    }
}

/// A library as an import needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryRoot {
    /// The root folder.
    pub root_path: String,
    /// `movies` or `shows`.
    pub kind: String,
}

/// A library in a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryInfo {
    /// The id.
    pub id: String,
    /// The name.
    pub name: String,
    /// `movies` or `shows`.
    pub kind: String,
}

/// Looks up libraries.
#[async_trait]
pub trait Libraries: Send + Sync {
    /// The library `id`, `None` when it does not exist.
    async fn library_root(&self, id: &str) -> Result<Option<LibraryRoot>, String>;
    /// Every library, by name.
    async fn libraries(&self) -> Result<Vec<LibraryInfo>, String> {
        Ok(Vec::new())
    }
    /// The folder under the library root that already holds the files of
    /// the title with these ids (`kind` is `movie` or `series`): the first
    /// path component of its files, the most common when there are several
    /// (ties go to the oldest file). `None` when no title matches or it has
    /// no files.
    async fn title_folder(
        &self,
        library_id: &str,
        kind: &str,
        tmdb: Option<u32>,
        tvdb: Option<u32>,
        imdb: Option<&str>,
    ) -> Result<Option<String>, String> {
        let _ = (library_id, kind, tmdb, tvdb, imdb);
        Ok(None)
    }
    /// The specials (season 0 episodes: number and title) of the show with
    /// these ids in `library_id`. Empty when the show or its specials are
    /// not in the library.
    async fn specials(
        &self,
        library_id: &str,
        tmdb: Option<u32>,
        tvdb: Option<u32>,
        imdb: Option<&str>,
    ) -> Result<Vec<(u32, String)>, String> {
        let _ = (library_id, tmdb, tvdb, imdb);
        Ok(Vec::new())
    }
}

#[async_trait]
impl Libraries for crate::catalog::Store {
    async fn library_root(&self, id: &str) -> Result<Option<LibraryRoot>, String> {
        match self.get_library(id).await {
            Ok(l) => Ok(Some(LibraryRoot {
                root_path: l.root_path,
                kind: l.kind,
            })),
            Err(crate::catalog::Error::NotFound) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    async fn title_folder(
        &self,
        library_id: &str,
        kind: &str,
        tmdb: Option<u32>,
        tvdb: Option<u32>,
        imdb: Option<&str>,
    ) -> Result<Option<String>, String> {
        let movie = kind == "movie";
        let target = serde_json::json!({
            "kind": if movie { "movie" } else { "episode" },
            "library_id": library_id,
            "tmdb_id": tmdb,
            "tvdb_id": tvdb,
            "imdb_id": imdb,
        });
        let db = self.db();
        let titles = crate::catalog::history::targets(db, &target)
            .await
            .map_err(|e| e.to_string())?;
        // Folder -> (files, oldest file).
        let mut folders: std::collections::HashMap<String, (usize, i64)> = Default::default();
        let mut seen = std::collections::HashSet::new();
        for title in titles.iter().filter(|t| seen.insert(t.id.clone())) {
            let rows = if movie {
                db.query(
                    "SELECT rel_path, added_at FROM video_files \
                     WHERE owner_kind = ? AND owner_id = ? AND removed_at IS NULL",
                )
                .bind(crate::catalog::OWNER_MOVIE)
                .bind(title.id.as_str())
                .fetch_all(db)
                .await
            } else {
                db.query(
                    "SELECT rel_path, added_at FROM video_files \
                     WHERE owner_kind = ? AND removed_at IS NULL AND owner_id IN \
                     (SELECT id FROM episodes WHERE series_id = ?)",
                )
                .bind(crate::catalog::OWNER_EPISODE)
                .bind(title.id.as_str())
                .fetch_all(db)
                .await
            }
            .map_err(|e| e.to_string())?;
            for row in &rows {
                let rel: String = row.get("rel_path").map_err(|e| e.to_string())?;
                let added: i64 = row.get("added_at").map_err(|e| e.to_string())?;
                let Some((first, _)) = rel.split_once('/') else {
                    continue;
                };
                let entry = folders.entry(first.to_string()).or_insert((0, added));
                entry.0 += 1;
                entry.1 = entry.1.min(added);
            }
        }
        Ok(folders
            .into_iter()
            .max_by(|a, b| {
                a.1 .0
                    .cmp(&b.1 .0)
                    .then(b.1 .1.cmp(&a.1 .1))
                    .then(b.0.cmp(&a.0))
            })
            .map(|(folder, _)| folder))
    }

    async fn specials(
        &self,
        library_id: &str,
        tmdb: Option<u32>,
        tvdb: Option<u32>,
        imdb: Option<&str>,
    ) -> Result<Vec<(u32, String)>, String> {
        let target = serde_json::json!({
            "kind": "episode",
            "library_id": library_id,
            "tmdb_id": tmdb,
            "tvdb_id": tvdb,
            "imdb_id": imdb,
        });
        let db = self.db();
        let titles = crate::catalog::history::targets(db, &target)
            .await
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for title in titles.iter().filter(|t| seen.insert(t.id.clone())) {
            let rows = db
                .query(
                    "SELECT e.number, e.title FROM episodes e JOIN seasons s ON s.id = e.season_id \
                     WHERE e.series_id = ? AND s.number = 0 ORDER BY e.number",
                )
                .bind(title.id.as_str())
                .fetch_all(db)
                .await
                .map_err(|e| e.to_string())?;
            for row in &rows {
                let number: i64 = row.get("number").map_err(|e| e.to_string())?;
                let name: String = row.get("title").map_err(|e| e.to_string())?;
                if let Ok(number) = u32::try_from(number) {
                    out.push((number, name));
                }
            }
        }
        Ok(out)
    }

    async fn libraries(&self) -> Result<Vec<LibraryInfo>, String> {
        Ok(self
            .list_libraries()
            .await
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|l| LibraryInfo {
                id: l.id,
                name: l.name,
                kind: l.kind,
            })
            .collect())
    }
}

/// One file of an on-demand download.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamFile {
    /// Its path inside the download, `/`-separated.
    pub path: String,
    /// Its size in bytes.
    pub size: u64,
    /// The marker that stands for it in the library.
    pub marker: crate::storage::stream::Marker,
}

/// Lists the files of on-demand downloads (outputs starting with
/// [`crate::download::STREAM_PREFIX`]).
#[async_trait]
pub trait StreamFiles: Send + Sync {
    /// The files of `output`.
    async fn files(&self, output: &str) -> Result<Vec<StreamFile>, String>;
}

/// Starts a scan after an import.
#[async_trait]
pub trait ScanTrigger: Send + Sync {
    /// Asks for a scan of the library `id`.
    async fn scan(&self, library_id: &str);
}

#[async_trait]
impl ScanTrigger for crate::scan::Starter {
    async fn scan(&self, library_id: &str) {
        if let Err(e) = self.start(library_id, "").await {
            tracing::warn!(library = library_id, error = %e, "import: the scan did not start");
        }
    }
}

/// An import that did not happen.
#[derive(Debug, Error, PartialEq)]
pub enum ImportError {
    /// The grab names no title, so moss does not know where it goes.
    #[error("import: the grab names no title; import it by hand")]
    NoTarget,
    /// The target's library is gone.
    #[error("import: the library no longer exists")]
    NoLibrary,
    /// The target does not fit the library (an episode for a film library).
    #[error("import: a {0} cannot go into this library")]
    WrongLibrary(&'static str),
    /// The download folder holds no video file moss could use.
    #[error("import: no video file for the title in {0}")]
    NoVideo(String),
    /// Video files were found, but none is a wanted episode.
    #[error("import: could not tell which episode {0} is")]
    NoEpisodeMatch(String),
    /// The naming engine gave no name.
    #[error("import: the naming settings give no file name")]
    NoName,
    /// Another file is already at the target path.
    #[error("import: another file is already at {0}")]
    Exists(String),
    /// A file operation failed.
    #[error("import: {0}")]
    Io(String),
    /// A store failed.
    #[error("import: {0}")]
    Store(String),
}

/// The wanted episodes (season, number, title) one video file stands for.
/// Order: season and episode numbers first (with none listed, every episode
/// of the target's season; else each by [`crate::catalog::at_place`]: the
/// wanted episode at that place, in the target's season or the one it
/// names, else the one whose place in the other episode order it is), then
/// absolute numbers against the target's absolute numbers, then, for a lone
/// file with no episode number that the target's single episode does not
/// contradict, that one episode (grabs stored before `absolute` existed,
/// renamed files).
fn match_episodes(
    numbers: &Episodes,
    season: u32,
    wanted: &[TargetEpisode],
    single: bool,
) -> Vec<(u32, u32, String)> {
    let found = |e: &TargetEpisode| (e.season.unwrap_or(season), e.number, e.title.clone());
    let mut out: Vec<(u32, u32, String)> = Vec::new();
    if !numbers.episodes.is_empty() {
        let file_season = numbers.seasons.first().copied().unwrap_or(season);
        if wanted.is_empty() {
            if file_season == season {
                out = numbers
                    .episodes
                    .iter()
                    .map(|n| (season, *n, String::new()))
                    .collect();
            }
        } else {
            // A wanted episode at the file's place, else the one whose
            // place in the series' other episode order it is.
            out = numbers
                .episodes
                .iter()
                .filter_map(|n| {
                    crate::catalog::at_place(
                        wanted,
                        (i64::from(file_season), i64::from(*n)),
                        |e| (i64::from(e.season.unwrap_or(season)), i64::from(e.number)),
                        |e| e.alt.map(|[s, n]| (i64::from(s), i64::from(n))),
                    )
                    .map(found)
                })
                .collect();
        }
    } else if !numbers.absolute.is_empty() {
        out = wanted
            .iter()
            .filter(|e| e.absolute.is_some_and(|a| numbers.absolute.contains(&a)))
            .map(found)
            .collect();
    }
    if out.is_empty() && single && numbers.episodes.is_empty() && wanted.len() == 1 {
        let e = &wanted[0];
        let contradicts = e
            .absolute
            .is_some_and(|x| !numbers.absolute.is_empty() && !numbers.absolute.contains(&x));
        if !contradicts {
            out.push(found(e));
        }
    }
    out
}

/// Whether `video` (found under the download at `root`) is an extra of a
/// pack, left out before episodes are matched: a creditless opening or
/// ending (`NCOP`, `NCED`, `NC OP`, `Creditless`), an opening or ending
/// with a number but no episode (`OP2`, `ED 1`), a promo, commercial,
/// menu, trailer or preview (`PV`, `CM`, `Menu`, `Trailer`, `Preview`)
/// unless the name has a season and episode number, or a file under an
/// `Extras` or `SPs` folder with no episode number.
fn is_extra(video: &Video, root: &Path) -> bool {
    let stem = video
        .path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let words: Vec<&str> = stem
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let numbers = parse(
        video
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(""),
    )
    .episodes;
    let no_episode = numbers.episodes.is_empty() && numbers.absolute.is_empty();
    let creditless = |w: &str| {
        w == "creditless"
            || w.strip_prefix("nc").is_some_and(|rest| {
                let digits = rest.strip_prefix("op").or_else(|| rest.strip_prefix("ed"));
                digits.is_some_and(numbered)
            })
    };
    let op_ed = |w: &str| {
        w.strip_prefix("op")
            .or_else(|| w.strip_prefix("ed"))
            .is_some_and(|rest| !rest.is_empty() && numbered(rest))
    };
    let promo = |w: &str| {
        matches!(
            w,
            "menu" | "menus" | "trailer" | "trailers" | "preview" | "previews"
        ) || w.strip_prefix("pv").is_some_and(numbered)
            || w.strip_prefix("cm").is_some_and(numbered)
    };
    for (i, w) in words.iter().enumerate() {
        let next = words.get(i + 1).copied().unwrap_or("");
        if creditless(w) || (*w == "nc" && (op_ed(next) || next == "op" || next == "ed")) {
            return true;
        }
        // `OP2`, `ED 1`: the parser may read the opening's number as an
        // absolute episode, so only another number counts as an episode.
        let op_number = if op_ed(w) {
            Some(w[2..].trim_end_matches(|c: char| c.is_ascii_lowercase()))
        } else if (*w == "op" || *w == "ed")
            && !next.is_empty()
            && next.chars().all(|c| c.is_ascii_digit())
        {
            Some(next)
        } else {
            None
        };
        if let Some(n) = op_number {
            let n: Option<u32> = n.parse().ok();
            if numbers.episodes.is_empty() && numbers.absolute.iter().all(|a| Some(*a) == n) {
                return true;
            }
        }
        if numbers.episodes.is_empty() && promo(w) {
            return true;
        }
    }
    if no_episode {
        let rel = video.path.strip_prefix(root).unwrap_or(&video.path);
        let in_extras = rel.parent().is_some_and(|dir| {
            dir.components().any(|c| {
                let name = c.as_os_str().to_string_lossy().to_ascii_lowercase();
                name == "extras" || name == "sps"
            })
        });
        if in_extras {
            return true;
        }
    }
    false
}

/// Whether `rest` is empty or a number with an optional letter (`1`, `2a`):
/// what follows `NCOP`, `OP`, `PV` and the like.
fn numbered(rest: &str) -> bool {
    let digits = rest.trim_end_matches(|c: char| c.is_ascii_lowercase());
    rest.is_empty()
        || (!digits.is_empty()
            && rest.len() - digits.len() <= 1
            && digits.chars().all(|c| c.is_ascii_digit()))
}

/// The episode number of a `.5` episode (`Show - 12.5`, `S01E12.5`): a
/// recap or special between two episodes, which the guide keeps in season
/// 0. `None` for any other name.
fn half_episode(name: &str) -> Option<u32> {
    static HALF: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)(?:^|[\s_.\-\[(#e])(\d{1,4})\.5(?:\D|$)").expect("a valid pattern")
    });
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(name);
    HALF.captures(stem)?.get(1)?.as_str().parse().ok()
}

/// Lower-case words of `text`, letters and digits only.
fn words_of(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// The special (number, title) whose title the file name holds, as whole
/// words in order; the longest such title wins.
fn special_for(name: &str, specials: &[(u32, String)]) -> Option<(u32, String)> {
    let file = words_of(name);
    specials
        .iter()
        .filter(|(_, title)| {
            let t = words_of(title);
            !t.is_empty() && file.windows(t.len()).any(|w| w == t.as_slice())
        })
        .max_by_key(|(_, title)| words_of(title).len())
        .cloned()
}

/// What an import did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imported {
    /// The files written, as full paths.
    pub files: Vec<PathBuf>,
    /// Target paths left alone because the file already there ranks better
    /// than the release under the title's quality profile.
    pub kept: Vec<PathBuf>,
    /// The library scanned.
    pub library_id: String,
}

/// Imports finished downloads.
#[derive(Clone)]
pub struct Importer {
    libraries: Arc<dyn Libraries>,
    naming: NamingStore,
    quality: QualityStore,
    scans: Option<Arc<dyn ScanTrigger>>,
    streams: Option<Arc<dyn StreamFiles>>,
    marks: Option<crate::platform::db::Db>,
}

/// A video file found in a download.
#[derive(Debug, Clone)]
struct Video {
    path: PathBuf,
    size: u64,
    /// Set for an on-demand file: the marker to write instead of moving it.
    marker: Option<crate::storage::stream::Marker>,
}

fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| VIDEO_EXTENSIONS.iter().any(|v| v.eq_ignore_ascii_case(e)))
}

fn is_sample(v: &Video) -> bool {
    let name = v
        .path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    v.size < SAMPLE_MAX_BYTES
        && name
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w == "sample")
}

/// The video files under `path` (a file or a folder), samples left out.
fn videos(path: &Path) -> Result<Vec<Video>, ImportError> {
    let meta =
        std::fs::metadata(path).map_err(|e| ImportError::Io(format!("{}: {e}", path.display())))?;
    let mut out = Vec::new();
    if meta.is_file() {
        if is_video(path) {
            out.push(Video {
                path: path.to_path_buf(),
                size: meta.len(),
                marker: None,
            });
        }
    } else {
        let mut stack = vec![path.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let entries = std::fs::read_dir(&dir)
                .map_err(|e| ImportError::Io(format!("{}: {e}", dir.display())))?;
            for entry in entries.flatten() {
                let p = entry.path();
                let Ok(m) = entry.metadata() else { continue };
                if m.is_dir() {
                    stack.push(p);
                } else if m.is_file() && is_video(&p) {
                    out.push(Video {
                        path: p,
                        size: m.len(),
                        marker: None,
                    });
                }
            }
        }
    }
    out.retain(|v| !is_sample(v));
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

/// Puts `from` at `to`: a hardlink when possible, else a copy (torrents) or
/// a move (Usenet). A file of the same size already at `to` counts as done.
/// With `replace`, a different file at `to` is replaced: the new one is
/// written under a temporary name and then renamed over it, so the target
/// path always holds a whole file.
fn transfer(from: &Path, to: &Path, protocol: Protocol, replace: bool) -> Result<(), ImportError> {
    let io = |e: std::io::Error| ImportError::Io(format!("{}: {e}", to.display()));
    if let Ok(existing) = std::fs::metadata(to) {
        let size = std::fs::metadata(from).map(|m| m.len()).unwrap_or(u64::MAX);
        if existing.len() == size {
            return Ok(());
        }
        if !replace {
            return Err(ImportError::Exists(to.display().to_string()));
        }
        let tmp = to.with_extension("kownip-replace");
        let _ = std::fs::remove_file(&tmp);
        place(from, &tmp, protocol).map_err(io)?;
        return std::fs::rename(&tmp, to).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            io(e)
        });
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    place(from, to, protocol).map_err(io)
}

/// Puts `from` at `to`, a free path: a hardlink when possible, else a copy
/// (torrents) or a move (Usenet).
fn place(from: &Path, to: &Path, protocol: Protocol) -> std::io::Result<()> {
    if std::fs::hard_link(from, to).is_ok() {
        if protocol == Protocol::Usenet {
            // The library keeps the bytes; the download folder can go.
            let _ = std::fs::remove_file(from);
        }
        return Ok(());
    }
    match protocol {
        Protocol::Torrent => copy_whole(from, to)?,
        Protocol::Usenet => {
            if std::fs::rename(from, to).is_err() {
                copy_whole(from, to)?;
                let _ = std::fs::remove_file(from);
            }
        }
    }
    Ok(())
}

/// Whether `to` holds something other than what `video` would put there: a
/// file of another size, or another marker.
fn holds_other(video: &Video, to: &Path) -> bool {
    match &video.marker {
        Some(marker) => {
            let text = serde_json::to_string(marker).expect("a marker is JSON");
            to.exists() && !std::fs::read_to_string(to).is_ok_and(|existing| existing == text)
        }
        None => match std::fs::metadata(to) {
            Ok(existing) => existing.len() != video.size,
            Err(_) => false,
        },
    }
}

/// Writes `marker` at `to`. The same marker already there counts as done;
/// another one is replaced only with `replace`.
fn write_marker(
    marker: &crate::storage::stream::Marker,
    to: &Path,
    replace: bool,
) -> Result<(), ImportError> {
    let io = |e: std::io::Error| ImportError::Io(format!("{}: {e}", to.display()));
    let text = serde_json::to_string(marker).expect("a marker is JSON");
    if to.exists() {
        if std::fs::read_to_string(to).is_ok_and(|existing| existing == text) {
            return Ok(());
        }
        if !replace {
            return Err(ImportError::Exists(to.display().to_string()));
        }
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    let tmp = to.with_extension("kownip-partial");
    std::fs::write(&tmp, text).map_err(io)?;
    std::fs::rename(&tmp, to).map_err(io)
}

/// Copies through a temporary name, so a half-copied file never sits at
/// the target path.
fn copy_whole(from: &Path, to: &Path) -> std::io::Result<()> {
    let tmp = to.with_extension("kownip-partial");
    std::fs::copy(from, &tmp)?;
    std::fs::rename(&tmp, to).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{}", e.to_ascii_lowercase()))
        .unwrap_or_default()
}

/// `path` relative to `root`, with `/` between the parts.
fn rel_of(root: &str, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(Path::new(root)).ok()?;
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn join(root: &str, rel: &str) -> PathBuf {
    let mut path = PathBuf::from(root);
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        path.push(part);
    }
    path
}

impl Importer {
    /// An importer. `scans` starts a library scan after each import.
    pub fn new(
        libraries: Arc<dyn Libraries>,
        naming: NamingStore,
        quality: QualityStore,
        scans: Option<Arc<dyn ScanTrigger>>,
    ) -> Importer {
        Importer {
            libraries,
            naming,
            quality,
            scans,
            streams: None,
            marks: None,
        }
    }

    /// Leaves an import mark in `db` for each file written, so the scan
    /// takes the file's quality from the release name and writes the
    /// `imported` history (see `catalog::file_quality`).
    pub fn with_marks(mut self, db: crate::platform::db::Db) -> Importer {
        self.marks = Some(db);
        self
    }

    /// Lists on-demand downloads' files with `streams`.
    pub fn with_streams(mut self, streams: Arc<dyn StreamFiles>) -> Importer {
        self.streams = Some(streams);
        self
    }

    /// The facts of a file, as the naming engine needs them.
    async fn file_info(&self, video: &Video, release_title: &str) -> Result<FileInfo, ImportError> {
        let titles = self
            .quality
            .titles()
            .await
            .map_err(|e| ImportError::Store(e.to_string()))?;
        // The release name says more than a renamed file: prefer it.
        let parsed = parse(release_title);
        let stem = video
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        Ok(FileInfo {
            quality: Some(QualityName {
                title: titles
                    .get(&parsed.quality)
                    .cloned()
                    .unwrap_or_else(|| parsed.quality.name().to_string()),
                version: parsed.revision.version,
                real: parsed.revision.real,
                anime: false,
            }),
            release_group: parsed.group.clone(),
            scene_name: Some(release_title.to_string()),
            original_filename: Some(stem),
            edition: parsed.edition.clone(),
            media: None,
            custom_formats: Vec::new(),
            extension: extension(&video.path),
            is_new: true,
        })
    }

    /// The title folder to import into: the one a request picked, else the
    /// one that already holds the title's files, else `None` (the naming
    /// engine's folder). A failed lookup is logged and counts as none.
    async fn existing_folder(
        &self,
        picked: &Option<String>,
        library_id: &str,
        kind: &str,
        tmdb: Option<u32>,
        tvdb: Option<u32>,
        imdb: Option<&str>,
    ) -> Option<String> {
        if picked.is_some() {
            return picked.clone();
        }
        match self
            .libraries
            .title_folder(library_id, kind, tmdb, tvdb, imdb)
            .await
        {
            Ok(folder) => folder,
            Err(e) => {
                tracing::warn!(library = %library_id, error = %e, "import: cannot look up the title's folder");
                None
            }
        }
    }

    /// Whether the release `release_title` may replace the other file at
    /// `rel` (a path under the library root): when the grab `grab_id` was an
    /// administrator's pick, or when the release ranks equal or better than
    /// that file under the title's quality profile (quality rank, then
    /// revision, then custom format score). The file's stored quality and
    /// release name count when the library knows it, else the release name
    /// of an import not scanned yet, else the file's name.
    /// With no profile at all, the release replaces the file.
    async fn may_replace(
        &self,
        library_id: &str,
        rel: &str,
        release_title: &str,
        grab_id: Option<&str>,
    ) -> Result<bool, ImportError> {
        use crate::platform::db::Row;
        let store = |e: crate::platform::db::Error| ImportError::Store(e.to_string());
        let mut known: Option<Row> = None;
        let mut profile_id: Option<String> = None;
        let mut mark_title: Option<String> = None;
        if let Some(db) = &self.marks {
            if let Some(grab) = grab_id {
                let rows = db
                    .query("SELECT data FROM title_history WHERE grab_id = ? AND event = ?")
                    .bind(grab)
                    .bind(crate::catalog::history::event::GRABBED)
                    .fetch_all(db)
                    .await
                    .map_err(store)?;
                for row in rows {
                    let data: Option<String> = row.get("data").map_err(store)?;
                    let manual = data
                        .and_then(|d| serde_json::from_str::<serde_json::Value>(&d).ok())
                        .and_then(|d| d.get("manual").and_then(serde_json::Value::as_bool))
                        .unwrap_or(false);
                    if manual {
                        return Ok(true);
                    }
                }
            }
            known = db
                .query(
                    "SELECT release_title, quality, owner_kind, owner_id FROM video_files \
                     WHERE library_id = ? AND rel_path = ? AND removed_at IS NULL",
                )
                .bind(library_id)
                .bind(rel)
                .fetch_optional(db)
                .await
                .map_err(store)?;
            if known.is_none() {
                // Not scanned yet: an earlier import's mark names the file.
                mark_title = db
                    .query("SELECT release_title FROM import_marks WHERE library_id = ? AND rel_path = ?")
                    .bind(library_id)
                    .bind(rel)
                    .fetch_optional(db)
                    .await
                    .map_err(store)?
                    .map(|r| r.get::<String>("release_title"))
                    .transpose()
                    .map_err(store)?;
            }
            if let Some(row) = &known {
                let kind: String = row.get("owner_kind").map_err(store)?;
                let owner: String = row.get("owner_id").map_err(store)?;
                let sql = if kind == "movie" {
                    "SELECT profile_id FROM movies WHERE id = ?"
                } else {
                    "SELECT s.profile_id FROM episodes e JOIN series s ON s.id = e.series_id \
                     WHERE e.id = ?"
                };
                if let Some(r) = db
                    .query(sql)
                    .bind(owner)
                    .fetch_optional(db)
                    .await
                    .map_err(store)?
                {
                    profile_id = r.get("profile_id").map_err(store)?;
                }
            }
        }
        let mut profile = None;
        if let Some(id) = &profile_id {
            match self.quality.get_profile(id).await {
                Ok(p) => profile = Some(p.profile),
                Err(crate::admin::quality::store::Error::NotFound) => {}
                Err(e) => return Err(ImportError::Store(e.to_string())),
            }
        }
        if profile.is_none() {
            let defaults = self
                .marks
                .clone()
                .map(crate::admin::acquisition::store::Store::new);
            let id =
                super::requests::default_profile_id(&self.quality, defaults.as_ref(), library_id)
                    .await
                    .map_err(ImportError::Store)?;
            if let Some(id) = id {
                profile = Some(
                    self.quality
                        .get_profile(&id)
                        .await
                        .map_err(|e| ImportError::Store(e.to_string()))?
                        .profile,
                );
            }
        }
        let Some(profile) = profile else {
            return Ok(true);
        };
        let formats = self
            .quality
            .list_formats()
            .await
            .map_err(|e| ImportError::Store(e.to_string()))?;
        let formats =
            crate::release::FormatSet::new(formats.iter().map(|f| (f.id.as_str(), &f.format)));
        let (old_title, old_quality) = match &known {
            Some(row) => (
                row.get::<Option<String>>("release_title").map_err(store)?,
                row.get::<Option<String>>("quality").map_err(store)?,
            ),
            None => (mark_title, None),
        };
        let old = super::titles::held_of(
            &profile,
            &formats,
            rel,
            old_title.as_deref(),
            old_quality.as_deref(),
        );
        let new = super::titles::held_of(&profile, &formats, rel, Some(release_title), None);
        let key = |h: &crate::release::Held| {
            (
                profile.rank(h.quality),
                h.revision.real,
                h.revision.version,
                h.format_score,
            )
        };
        Ok(key(&new) >= key(&old))
    }

    /// Imports the download at `local_path` (a file or folder as moss sees
    /// it) for `target`.
    pub async fn import(
        &self,
        target: Option<&Target>,
        local_path: &str,
        release_title: &str,
        protocol: Protocol,
    ) -> Result<Imported, ImportError> {
        self.import_grab(target, local_path, release_title, protocol, None)
            .await
    }

    /// As [`Self::import`], for the grab `grab_id` (kept in the import
    /// marks, so the history rows link to the grab).
    pub async fn import_grab(
        &self,
        target: Option<&Target>,
        local_path: &str,
        release_title: &str,
        protocol: Protocol,
        grab_id: Option<&str>,
    ) -> Result<Imported, ImportError> {
        let target = target.ok_or(ImportError::NoTarget)?;
        let library = self
            .libraries
            .library_root(target.library_id())
            .await
            .map_err(ImportError::Store)?
            .ok_or(ImportError::NoLibrary)?;
        let config = self
            .naming
            .get()
            .await
            .map_err(|e| ImportError::Store(e.to_string()))?;
        let streamed = local_path.starts_with("kownip-stream:");
        let found = if streamed {
            let streams = self
                .streams
                .as_ref()
                .ok_or_else(|| ImportError::Io("on-demand files cannot be listed here".into()))?;
            let mut list: Vec<Video> = streams
                .files(local_path)
                .await
                .map_err(ImportError::Io)?
                .into_iter()
                .map(|f| Video {
                    path: PathBuf::from(&f.path),
                    size: f.size,
                    marker: Some(f.marker),
                })
                .filter(|v| is_video(&v.path) && !is_sample(v))
                .collect();
            list.sort_by(|a, b| a.path.cmp(&b.path));
            list
        } else {
            let source = PathBuf::from(local_path);
            tokio::task::spawn_blocking(move || videos(&source))
                .await
                .map_err(|e| ImportError::Io(e.to_string()))??
        };
        // On-demand files land as markers, under the same names.
        let ext_of = |v: &Video, file: &FileInfo| -> String {
            if v.marker.is_some() {
                crate::storage::stream::MARKER_EXTENSION.to_string()
            } else {
                file.extension.clone()
            }
        };

        // The request checked its folder; a stored target is checked again so
        // no file lands outside the library.
        if let Some(problem) = target
            .folder()
            .and_then(crate::admin::titles::moving::folder_name_problem)
        {
            return Err(ImportError::Io(format!("the request's {problem}")));
        }
        let library_id = target.library_id().to_string();
        let mut plan: Vec<(Video, PathBuf)> = Vec::new();
        match target {
            Target::Movie {
                title,
                year,
                imdb_id,
                tmdb_id,
                folder,
                ..
            } => {
                if library.kind != "movies" {
                    return Err(ImportError::WrongLibrary("film"));
                }
                let video = found
                    .iter()
                    .max_by_key(|v| v.size)
                    .ok_or_else(|| ImportError::NoVideo(local_path.to_string()))?;
                let info = MovieInfo {
                    title: title.clone(),
                    year: *year,
                    imdb: imdb_id.clone(),
                    tmdb: *tmdb_id,
                    ..MovieInfo::default()
                };
                let file = self.file_info(video, release_title).await?;
                let name = config.movie_file_name(&info, &file);
                if name.is_empty() {
                    return Err(ImportError::NoName);
                }
                let existing = self
                    .existing_folder(
                        folder,
                        &library_id,
                        "movie",
                        *tmdb_id,
                        None,
                        imdb_id.as_deref(),
                    )
                    .await;
                let rel = format!(
                    "{}/{name}{}",
                    existing.unwrap_or_else(|| config.movie_folder_name(&info)),
                    ext_of(video, &file)
                );
                plan.push((video.clone(), join(&library.root_path, &rel)));
            }
            Target::Episode {
                title,
                year,
                imdb_id,
                tmdb_id,
                tvdb_id,
                season,
                episodes,
                folder,
                ..
            } => {
                if library.kind == "movies" {
                    return Err(ImportError::WrongLibrary("show"));
                }
                let series = SeriesInfo {
                    title: title.clone(),
                    year: *year,
                    imdb: imdb_id.clone(),
                    tvdb: *tvdb_id,
                    tmdb: *tmdb_id,
                    ..SeriesInfo::default()
                };
                let existing = self
                    .existing_folder(
                        folder,
                        &library_id,
                        "series",
                        *tmdb_id,
                        *tvdb_id,
                        imdb_id.as_deref(),
                    )
                    .await;
                // Extras of a pack (creditless openings, promos, ...) are
                // left out before matching; the rest of the pack imports.
                let source_root = PathBuf::from(local_path);
                let found: Vec<&Video> = found
                    .iter()
                    .filter(|v| {
                        let extra = is_extra(v, &source_root);
                        if extra {
                            tracing::debug!(file = %v.path.display(), "import: an extra of the pack; left out");
                        }
                        !extra
                    })
                    .collect();
                // `.5` episodes go to the season 0 special the name holds
                // the title of; without one they are left out.
                let mut specials: Option<Vec<(u32, String)>> = None;
                let single = found.len() == 1;
                for video in found.iter().copied() {
                    let file_name = video
                        .path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("");
                    if let Some(half) = half_episode(file_name) {
                        if specials.is_none() {
                            specials = Some(
                                self.libraries
                                    .specials(&library_id, *tmdb_id, *tvdb_id, imdb_id.as_deref())
                                    .await
                                    .unwrap_or_else(|e| {
                                        tracing::warn!(error = %e, "import: cannot list the show's specials");
                                        Vec::new()
                                    }),
                            );
                        }
                        let Some((number, special)) =
                            special_for(file_name, specials.as_deref().unwrap_or_default())
                        else {
                            tracing::warn!(file = %file_name, episode = %format!("{half}.5"), "import: no special matches this .5 episode; it is left out");
                            continue;
                        };
                        let eps = [EpisodeInfo {
                            season: 0,
                            number,
                            title: special,
                            ..EpisodeInfo::default()
                        }];
                        let file = self.file_info(video, release_title).await?;
                        let name = config
                            .episode_file_name(&series, &eps, &file, 0, &Limits::default())
                            .map_err(|_| ImportError::NoName)?;
                        if name.is_empty() {
                            return Err(ImportError::NoName);
                        }
                        let rel = format!(
                            "{}/{}/{name}{}",
                            existing
                                .clone()
                                .unwrap_or_else(|| config.series_folder_name(&series)),
                            config.season_folder_name(&series, 0, None),
                            ext_of(video, &file)
                        );
                        plan.push((video.clone(), join(&library.root_path, &rel)));
                        continue;
                    }
                    // A lone file may be renamed by the poster: the release
                    // name numbers it then.
                    let mut numbers = parse(file_name).episodes;
                    if numbers.episodes.is_empty() && numbers.absolute.is_empty() && single {
                        numbers = parse(release_title).episodes;
                    }
                    let mut eps: Vec<EpisodeInfo> =
                        match_episodes(&numbers, *season, episodes, single)
                            .into_iter()
                            .map(|(season, number, title)| EpisodeInfo {
                                season,
                                number,
                                title,
                                ..EpisodeInfo::default()
                            })
                            .collect();
                    // One file is one season's episodes: those of the
                    // first it holds.
                    let Some(file_season) = eps.first().map(|e| e.season) else {
                        continue;
                    };
                    eps.retain(|e| e.season == file_season);
                    let file = self.file_info(video, release_title).await?;
                    let name = config
                        .episode_file_name(&series, &eps, &file, 0, &Limits::default())
                        .map_err(|_| ImportError::NoName)?;
                    if name.is_empty() {
                        return Err(ImportError::NoName);
                    }
                    let rel = format!(
                        "{}/{}/{name}{}",
                        existing
                            .clone()
                            .unwrap_or_else(|| config.series_folder_name(&series)),
                        config.season_folder_name(&series, file_season, None),
                        ext_of(video, &file)
                    );
                    plan.push((video.clone(), join(&library.root_path, &rel)));
                }
                if plan.is_empty() {
                    if found.is_empty() {
                        return Err(ImportError::NoVideo(local_path.to_string()));
                    }
                    let names: Vec<String> = found
                        .iter()
                        .map(|v| {
                            v.path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default()
                        })
                        .collect();
                    return Err(ImportError::NoEpisodeMatch(names.join(", ")));
                }
            }
        }

        // A target path that holds another file or marker is replaced only
        // when the release ranks equal or better than it (or an
        // administrator picked the release); else that file stays.
        let checks = plan.clone();
        let differs: Vec<bool> = tokio::task::spawn_blocking(move || {
            checks.iter().map(|(v, to)| holds_other(v, to)).collect()
        })
        .await
        .map_err(|e| ImportError::Io(e.to_string()))?;
        let mut moves: Vec<(Video, PathBuf, bool)> = Vec::new();
        let mut kept: Vec<PathBuf> = Vec::new();
        for ((video, to), other) in plan.into_iter().zip(differs) {
            if !other {
                moves.push((video, to, false));
                continue;
            }
            let rel = rel_of(&library.root_path, &to).unwrap_or_default();
            if self
                .may_replace(&library_id, &rel, release_title, grab_id)
                .await?
            {
                moves.push((video, to, true));
            } else {
                tracing::info!(file = %rel, release = %release_title, "import: a better file is already there; it stays");
                kept.push(to);
            }
        }
        let plan: Vec<(Video, PathBuf)> = moves
            .iter()
            .map(|(v, to, _)| (v.clone(), to.clone()))
            .collect();
        tokio::task::spawn_blocking(move || {
            for (video, to, replace) in &moves {
                match &video.marker {
                    Some(marker) => write_marker(marker, to, *replace)?,
                    None => transfer(&video.path, to, protocol, *replace)?,
                }
            }
            Ok::<(), ImportError>(())
        })
        .await
        .map_err(|e| ImportError::Io(e.to_string()))??;
        if plan.is_empty() {
            return Ok(Imported {
                files: Vec::new(),
                kept,
                library_id,
            });
        }

        if let Some(db) = &self.marks {
            let target_json = serde_json::to_string(target).ok();
            for (_, to) in &plan {
                let Some(rel) = rel_of(&library.root_path, to) else {
                    continue;
                };
                if let Err(e) = crate::catalog::file_quality::put_import_mark(
                    db,
                    &library_id,
                    &rel,
                    release_title,
                    grab_id,
                    target_json.as_deref(),
                )
                .await
                {
                    tracing::warn!(file = %rel, error = %e, "import: cannot leave the import mark");
                }
            }
        }
        if let Some(scans) = &self.scans {
            scans.scan(&library_id).await;
        }
        Ok(Imported {
            files: plan.into_iter().map(|(_, to)| to).collect(),
            kept,
            library_id,
        })
    }
}
