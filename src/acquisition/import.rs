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
    /// Its title, for the file name.
    #[serde(default)]
    pub title: String,
    /// The absolute number (anime), when the grab knew it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absolute: Option<u32>,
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

/// The wanted episodes (number, title) one video file stands for. Order:
/// season and episode numbers first (the season must be the target's; a
/// target that lists episodes keeps only those), then absolute numbers
/// against the target's absolute numbers, then, for a lone file with no
/// episode number that the target's single episode does not contradict, that
/// one episode (grabs stored before `absolute` existed, renamed files).
fn match_episodes(
    numbers: &Episodes,
    season: u32,
    wanted: &[TargetEpisode],
    single: bool,
) -> Vec<(u32, String)> {
    let mut out: Vec<(u32, String)> = Vec::new();
    if !numbers.episodes.is_empty() {
        let file_season = numbers.seasons.first().copied().unwrap_or(season);
        if file_season == season {
            out = numbers
                .episodes
                .iter()
                .filter(|n| wanted.is_empty() || wanted.iter().any(|e| e.number == **n))
                .map(|n| {
                    let title = wanted
                        .iter()
                        .find(|e| e.number == *n)
                        .map(|e| e.title.clone())
                        .unwrap_or_default();
                    (*n, title)
                })
                .collect();
        }
    } else if !numbers.absolute.is_empty() {
        out = wanted
            .iter()
            .filter(|e| e.absolute.is_some_and(|a| numbers.absolute.contains(&a)))
            .map(|e| (e.number, e.title.clone()))
            .collect();
    }
    if out.is_empty() && single && numbers.episodes.is_empty() && wanted.len() == 1 {
        let e = &wanted[0];
        let contradicts = e
            .absolute
            .is_some_and(|x| !numbers.absolute.is_empty() && !numbers.absolute.contains(&x));
        if !contradicts {
            out.push((e.number, e.title.clone()));
        }
    }
    out
}

/// What an import did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imported {
    /// The files written, as full paths.
    pub files: Vec<PathBuf>,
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
fn transfer(from: &Path, to: &Path, protocol: Protocol) -> Result<(), ImportError> {
    let io = |e: std::io::Error| ImportError::Io(format!("{}: {e}", to.display()));
    if let Ok(existing) = std::fs::metadata(to) {
        let size = std::fs::metadata(from).map(|m| m.len()).unwrap_or(u64::MAX);
        if existing.len() == size {
            return Ok(());
        }
        return Err(ImportError::Exists(to.display().to_string()));
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    if std::fs::hard_link(from, to).is_ok() {
        if protocol == Protocol::Usenet {
            // The library keeps the bytes; the download folder can go.
            let _ = std::fs::remove_file(from);
        }
        return Ok(());
    }
    match protocol {
        Protocol::Torrent => {
            copy_whole(from, to).map_err(io)?;
        }
        Protocol::Usenet => {
            if std::fs::rename(from, to).is_err() {
                copy_whole(from, to).map_err(io)?;
                let _ = std::fs::remove_file(from);
            }
        }
    }
    Ok(())
}

/// Writes `marker` at `to`. The same marker already there counts as done.
fn write_marker(marker: &crate::storage::stream::Marker, to: &Path) -> Result<(), ImportError> {
    let io = |e: std::io::Error| ImportError::Io(format!("{}: {e}", to.display()));
    let text = serde_json::to_string(marker).expect("a marker is JSON");
    if let Ok(existing) = std::fs::read_to_string(to) {
        if existing == text {
            return Ok(());
        }
        return Err(ImportError::Exists(to.display().to_string()));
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
                let single = found.len() == 1;
                for video in &found {
                    // A lone file may be renamed by the poster: the release
                    // name numbers it then.
                    let file_name = video
                        .path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("");
                    let mut numbers = parse(file_name).episodes;
                    if numbers.episodes.is_empty() && numbers.absolute.is_empty() && single {
                        numbers = parse(release_title).episodes;
                    }
                    let eps: Vec<EpisodeInfo> = match_episodes(&numbers, *season, episodes, single)
                        .into_iter()
                        .map(|(number, title)| EpisodeInfo {
                            season: *season,
                            number,
                            title,
                            ..EpisodeInfo::default()
                        })
                        .collect();
                    if eps.is_empty() {
                        continue;
                    }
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
                        config.season_folder_name(&series, *season, None),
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

        let moves = plan.clone();
        tokio::task::spawn_blocking(move || {
            for (video, to) in &moves {
                match &video.marker {
                    Some(marker) => write_marker(marker, to)?,
                    None => transfer(&video.path, to, protocol)?,
                }
            }
            Ok::<(), ImportError>(())
        })
        .await
        .map_err(|e| ImportError::Io(e.to_string()))??;

        if let Some(db) = &self.marks {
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
            library_id,
        })
    }
}
