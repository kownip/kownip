//! Removing a title from moss (`DELETE /api/v1/admin/{series|movies}/{id}`):
//! optionally with its files on disk, optionally keeping its folder out of
//! later scans.
//!
//! The rules (also in `api/openapi.yaml`):
//!
//! - The title folder is the common parent of its live files
//!   ([`title_folder`]). It is used as a folder only when it is strictly
//!   inside the library root (not empty, no `.` or `..` part) and no live file
//!   of another title is at or below it. Otherwise the title's live files are
//!   handled one by one.
//! - Deleting files: a folder is removed recursively, with everything in it,
//!   but only when its real path (symlinks resolved) is the library root plus
//!   the folder and it holds no video file that is not the title's. Otherwise
//!   (a symlink on the way, or another video in it) each live file is deleted
//!   on its own and the rest of the folder stays. A read-only root refuses the delete before anything goes.
//! - Disk first, rows second. When every file is gone the rows go. When
//!   something could not be deleted, the title stays: the files that are gone
//!   are marked removed, so no row points at a missing file, and the error
//!   lists what failed. A second delete retries.
//! - The delete hook ([`super::deletion`]) is told in the transaction that
//!   deletes the rows, or marks the gone files removed: the requests for the
//!   title (or for what the gone files held) follow it.
//! - Keeping files: the rows go. With `exclude`, the folder (or each live
//!   file, when there is no usable folder) becomes a scan exclusion of the
//!   library, so the next scan does not add the title back. The library root
//!   itself is never excluded.

use std::path::Path;

use super::libraries::{can_delete_files, remove_file, Removed};
use super::*;

/// Which kind of title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleKind {
    /// A row of `series`.
    Series,
    /// A row of `movies`.
    Movie,
}

impl TitleKind {
    /// `series` or `movie`, for messages and logs.
    pub fn name(self) -> &'static str {
        match self {
            TitleKind::Series => "series",
            TitleKind::Movie => "movie",
        }
    }
}

/// What a remove does with the title's files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoveOptions {
    /// Delete the files from disk.
    pub delete_files: bool,
    /// When the files stay: exclude them from later scans.
    pub exclude: bool,
}

impl Default for RemoveOptions {
    fn default() -> Self {
        RemoveOptions {
            delete_files: false,
            exclude: true,
        }
    }
}

/// What a successful remove did.
#[derive(Debug, Clone, Default)]
pub struct RemovedTitle {
    /// The rows that went.
    pub deleted: DeletedTitle,
    /// The ids of the files that were live before the remove.
    pub live_file_ids: Vec<String>,
    /// The folder removed from disk, when the files went as one folder.
    pub folder_deleted: Option<String>,
    /// How many files were deleted one by one.
    pub files_deleted: usize,
    /// The scan exclusions added.
    pub excluded: Vec<String>,
}

/// A path the remove could not delete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedPath {
    /// Relative to the library root.
    pub path: String,
    /// Why.
    pub reason: String,
}

/// Why a remove did not finish.
#[derive(Debug)]
pub enum RemoveError {
    /// No such title.
    NotFound,
    /// The files were to be deleted, but the library root is not writable.
    /// Nothing was changed.
    NotWritable,
    /// Some files could not be deleted. The title is kept; the files in
    /// `gone` were deleted and are marked removed.
    Partial {
        /// The ids of the files now marked removed.
        gone: Vec<String>,
        /// What could not be deleted.
        failed: Vec<FailedPath>,
    },
    /// The store failed.
    Store(Error),
}

impl From<Error> for RemoveError {
    fn from(e: Error) -> Self {
        match e {
            Error::NotFound => RemoveError::NotFound,
            e => RemoveError::Store(e),
        }
    }
}

/// How the title's files are handled: as one folder or one by one.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Folder(String),
    Files(Vec<String>),
}

/// Removes title `id` as [`RemoveOptions`] says (see the module notes), for
/// administrator `by` (the name the delete hook is told, see
/// [`super::deletion`]).
pub async fn remove_title(
    store: &Store,
    kind: TitleKind,
    id: &str,
    options: RemoveOptions,
    by: &str,
) -> std::result::Result<RemovedTitle, RemoveError> {
    let series = kind == TitleKind::Series;
    let owned = store.title_live_files(series, id).await?;
    let library = store.get_library(&owned.library_id).await?;
    let target = target(store, &owned, series).await?;
    let mut out = RemovedTitle {
        live_file_ids: owned.files.iter().map(|f| f.id.clone()).collect(),
        ..RemovedTitle::default()
    };
    let mut exclude = Vec::new();
    if options.delete_files && !owned.files.is_empty() {
        if !can_delete_files(&library.root_path) {
            return Err(RemoveError::NotWritable);
        }
        let root = library.root_path.clone();
        let rels: Vec<String> = owned.files.iter().map(|f| f.rel_path.clone()).collect();
        let disk = tokio::task::spawn_blocking(move || delete_from_disk(&root, target, &rels))
            .await
            .map_err(|e| RemoveError::Store(Error::Message(e.to_string())))?;
        if !disk.failed.is_empty() {
            let gone: Vec<String> = owned
                .files
                .iter()
                .filter(|f| file_gone(&library.root_path, &f.rel_path))
                .map(|f| f.id.clone())
                .collect();
            store.mark_files_deleted(&gone, by, false).await?;
            tracing::warn!(
                kind = kind.name(),
                id,
                title = %owned.title,
                failed = disk.failed.len(),
                gone = gone.len(),
                "titles: some files could not be deleted; the title is kept"
            );
            return Err(RemoveError::Partial {
                gone,
                failed: disk.failed,
            });
        }
        out.folder_deleted = disk.folder;
        out.files_deleted = disk.files_deleted;
    } else if !options.delete_files && options.exclude {
        exclude = match target {
            Some(Target::Folder(folder)) => vec![folder],
            Some(Target::Files(rels)) => rels,
            None => Vec::new(),
        };
    }
    out.deleted = match kind {
        TitleKind::Series => store.delete_series(id, &exclude, by).await?,
        TitleKind::Movie => store.delete_movie(id, &exclude, by).await?,
    };
    out.excluded = exclude;
    // The title's history went with it, so the delete is logged instead.
    tracing::info!(
        kind = kind.name(),
        id,
        title = %owned.title,
        library = %owned.library_id,
        delete_files = options.delete_files,
        folder_deleted = ?out.folder_deleted,
        files_deleted = out.files_deleted,
        excluded = ?out.excluded,
        "titles: title deleted"
    );
    Ok(out)
}

/// The folder or files the remove works on; `None` when the title has no
/// live file.
async fn target(
    store: &Store,
    owned: &TitleFiles,
    series: bool,
) -> std::result::Result<Option<Target>, RemoveError> {
    if owned.files.is_empty() {
        return Ok(None);
    }
    let rels: Vec<String> = owned.files.iter().map(|f| f.rel_path.clone()).collect();
    if let Some(folder) = title_folder(&rels, series).filter(|f| plain_folder(f)) {
        let under = store.live_files_under(&owned.library_id, &folder).await?;
        if under
            .iter()
            .all(|id| owned.files.iter().any(|f| &f.id == id))
        {
            return Ok(Some(Target::Folder(folder)));
        }
    }
    Ok(Some(Target::Files(rels)))
}

/// Whether `folder` names a folder strictly inside the root: not empty, not
/// absolute, and no empty, `.` or `..` part.
fn plain_folder(folder: &str) -> bool {
    !folder.is_empty()
        && !folder.starts_with('/')
        && !folder.contains('\\')
        && folder
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// What [`delete_from_disk`] did.
#[derive(Debug, Default)]
struct DiskResult {
    folder: Option<String>,
    files_deleted: usize,
    failed: Vec<FailedPath>,
}

/// Deletes the target below `root`. A folder whose real path is not the root
/// plus the folder (a symlink on the way) falls back to the files one by one.
fn delete_from_disk(root: &str, target: Option<Target>, rels: &[String]) -> DiskResult {
    let mut out = DiskResult::default();
    match target {
        None => {}
        Some(Target::Folder(folder)) => match delete_folder(root, &folder, rels) {
            FolderDelete::Deleted => out.folder = Some(folder),
            FolderDelete::Gone => {}
            FolderDelete::Failed(reason) => out.failed.push(FailedPath {
                path: folder,
                reason,
            }),
            FolderDelete::NotPlain => delete_files(root, rels, &mut out),
        },
        Some(Target::Files(rels)) => delete_files(root, &rels, &mut out),
    }
    out
}

fn delete_files(root: &str, rels: &[String], out: &mut DiskResult) {
    for rel in rels {
        match remove_file(root, rel) {
            Removed::Deleted => out.files_deleted += 1,
            Removed::Missing => {}
            Removed::Failed(reason) => out.failed.push(FailedPath {
                path: rel.clone(),
                reason,
            }),
        }
    }
}

enum FolderDelete {
    Deleted,
    /// It was not there.
    Gone,
    /// Its real path is not the root plus the folder.
    NotPlain,
    Failed(String),
}

/// Removes `folder` below `root` with everything in it, unless a video file
/// in it is not one of `rels` (the title's files): that folder is not the
/// title's alone, so it is [`FolderDelete::NotPlain`].
fn delete_folder(root: &str, folder: &str, rels: &[String]) -> FolderDelete {
    if !plain_folder(folder) {
        return FolderDelete::NotPlain;
    }
    let real_root = match std::fs::canonicalize(root) {
        Ok(path) => path,
        Err(e) => return FolderDelete::Failed(format!("the library folder cannot be read: {e}")),
    };
    let path = real_root.join(folder);
    let real = match std::fs::canonicalize(&path) {
        Ok(real) => real,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return FolderDelete::Gone,
        Err(e) => return FolderDelete::Failed(e.to_string()),
    };
    if real != path || real == real_root || !real.starts_with(&real_root) || !real.is_dir() {
        return FolderDelete::NotPlain;
    }
    match foreign_video(&real_root, &real, rels) {
        Ok(false) => {}
        Ok(true) => return FolderDelete::NotPlain,
        Err(e) => return FolderDelete::Failed(e.to_string()),
    }
    // `remove_dir_all` removes a symlink inside the folder, not its target.
    match std::fs::remove_dir_all(&real) {
        Ok(()) => FolderDelete::Deleted,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => FolderDelete::Gone,
        Err(e) => FolderDelete::Failed(e.to_string()),
    }
}

/// Whether `dir` (below `real_root`) holds, at any depth, a video file that
/// is not one of `rels`. Symlinks are not followed.
pub fn foreign_video(real_root: &Path, dir: &Path, rels: &[String]) -> std::io::Result<bool> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            if foreign_video(real_root, &path, rels)? {
                return Ok(true);
            }
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !crate::parse::is_video_file(&name) {
            continue;
        }
        let rel = path
            .strip_prefix(real_root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        if !rels.iter().any(|r| r.replace('\\', "/") == rel) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether `rel` below `root` is no longer on disk.
fn file_gone(root: &str, rel: &str) -> bool {
    matches!(
        std::fs::symlink_metadata(Path::new(root).join(rel)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
    )
}

/// The folder that holds every one of `rel_paths` (files relative to the
/// library root): their longest common parent. For a series a trailing season
/// folder (`Season 1`, `Specials`, `S01`) is dropped, so a series whose files
/// are all in one season still names its own folder. `None` for no files.
pub fn title_folder(rel_paths: &[String], series: bool) -> Option<String> {
    let mut common: Option<Vec<&str>> = None;
    for path in rel_paths {
        let mut parts: Vec<&str> = path.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
        parts.pop(); // the file name
        common = Some(match common {
            None => parts,
            Some(have) => have
                .iter()
                .zip(parts.iter())
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| *a)
                .collect(),
        });
    }
    let mut common = common?;
    if series && common.last().is_some_and(|last| is_season_folder(last)) {
        common.pop();
    }
    Some(common.join("/"))
}

fn is_season_folder(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    if lower == "specials" {
        return true;
    }
    let rest = lower
        .strip_prefix("season")
        .or_else(|| lower.strip_prefix("series"))
        .or_else(|| lower.strip_prefix('s'))
        .map(|r| r.trim_start_matches([' ', '_', '.', '-']));
    rest.is_some_and(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_digit()))
}
