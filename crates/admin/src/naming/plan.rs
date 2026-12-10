//! Deciding what a rename would do, and doing it on disk.
//!
//! [`classify`] checks proposed paths against the rules (safe, short enough,
//! not taken) and finds the files that travel with each video. [`move_file`]
//! and [`prune_empty`] touch the disk. Both are plain synchronous code; the
//! handler calls them from a blocking task.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;

use moss_release::naming::Limits;

/// Extensions of files that belong to a video and move with it.
const SIDECAR_EXTENSIONS: &[&str] = &[
    "srt", "ass", "ssa", "sub", "idx", "vtt", "sup", "nfo", "smi", "sbv",
];

/// What a rename does with one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// The file will move.
    Move,
    /// The file already has its name.
    Unchanged,
    /// The new path is taken, by a file on disk or by another file in the plan.
    Collision,
    /// A name or the whole path is over the limit.
    TooLong,
    /// The name could not be built (no episode, an empty format).
    MissingMetadata,
    /// The new path is not inside the library.
    Unsafe,
}

/// A file that travels with a video (a subtitle, an `.nfo`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Extra {
    pub from: String,
    pub to: String,
}

/// One file in a plan. Paths are relative to the library root, with `/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    pub file_id: String,
    pub from: String,
    pub to: String,
    pub status: Status,
    pub extras: Vec<Extra>,
}

/// A path the engine proposed for a file; `to` is `None` when it could not
/// build one.
#[derive(Debug, Clone)]
pub struct Proposal {
    pub file_id: String,
    pub from: String,
    pub to: Option<String>,
}

/// Judges every proposal. The result has one item per proposal, in order.
pub fn classify(root: &Path, proposals: Vec<Proposal>, limits: &Limits) -> Vec<Item> {
    let sources: HashSet<String> = proposals.iter().map(|p| key(&p.from)).collect();
    let mut claimed: HashMap<String, ()> = HashMap::new();
    let mut out = Vec::with_capacity(proposals.len());
    for proposal in proposals {
        let (to, status) = judge(root, &proposal, &sources, &mut claimed, limits);
        let extras = if status == Status::Move {
            extras_of(root, &proposal.from, &to)
        } else {
            Vec::new()
        };
        out.push(Item {
            file_id: proposal.file_id,
            from: proposal.from,
            to,
            status,
            extras,
        });
    }
    out
}

fn key(path: &str) -> String {
    path.to_lowercase()
}

fn judge(
    root: &Path,
    proposal: &Proposal,
    sources: &HashSet<String>,
    claimed: &mut HashMap<String, ()>,
    limits: &Limits,
) -> (String, Status) {
    let Some(to) = proposal.to.clone() else {
        return (proposal.from.clone(), Status::MissingMetadata);
    };
    if to == proposal.from {
        claimed.insert(key(&to), ());
        return (to, Status::Unchanged);
    }
    if !is_inside(&to) {
        return (to, Status::Unsafe);
    }
    if to.split('/').any(|part| part.len() > limits.max_name)
        || root.as_os_str().len() + 1 + to.len() > limits.max_path
    {
        return (to, Status::TooLong);
    }
    let target = key(&to);
    let moves_away = sources.contains(&target) && target != key(&proposal.from);
    if claimed.contains_key(&target) || moves_away {
        return (to, Status::Collision);
    }
    if exists_elsewhere(root, &proposal.from, &to) {
        return (to, Status::Collision);
    }
    claimed.insert(target, ());
    (to, Status::Move)
}

/// A relative path with no empty, `.` or `..` part and no NUL.
fn is_inside(rel: &str) -> bool {
    !rel.is_empty()
        && !rel.starts_with('/')
        && !rel.contains('\0')
        && rel
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// Whether `to` names a file that is not `from` itself. A case-only rename on
/// a case-insensitive disk finds the file under its new spelling: that is the
/// same file, not a collision.
fn exists_elsewhere(root: &Path, from: &str, to: &str) -> bool {
    let target = root.join(to);
    let Ok(target_meta) = fs::symlink_metadata(&target) else {
        return false;
    };
    match fs::symlink_metadata(root.join(from)) {
        Ok(source_meta) => !same_file(&source_meta, &target_meta),
        Err(_) => true,
    }
}

#[cfg(unix)]
fn same_file(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(not(unix))]
fn same_file(_: &fs::Metadata, _: &fs::Metadata) -> bool {
    false
}

/// The files beside `from` whose name starts with the video's name and a dot
/// (`Movie.en.srt` next to `Movie.mkv`), renamed to follow the video.
pub fn extras_of(root: &Path, from: &str, to: &str) -> Vec<Extra> {
    let (from_dir, from_name) = split(from);
    let (to_dir, to_name) = split(to);
    let old_stem = strip_extension(from_name);
    let new_stem = strip_extension(to_name);
    let Ok(entries) = fs::read_dir(root.join(from_dir)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if name == from_name || !is_sidecar(&name) {
            continue;
        }
        let Some(rest) = name
            .strip_prefix(old_stem)
            .filter(|rest| rest.starts_with('.'))
        else {
            continue;
        };
        out.push(Extra {
            from: join(from_dir, &name),
            to: join(to_dir, &format!("{new_stem}{rest}")),
        });
    }
    out.sort_by(|a, b| a.from.cmp(&b.from));
    out
}

pub fn is_sidecar(name: &str) -> bool {
    name.rsplit('.')
        .next()
        .map(|ext| SIDECAR_EXTENSIONS.contains(&ext.to_lowercase().as_str()))
        .unwrap_or(false)
}

fn split(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        Some(slash) => (&path[..slash], &path[slash + 1..]),
        None => ("", path),
    }
}

fn strip_extension(name: &str) -> &str {
    match name.rfind('.') {
        Some(dot) if dot > 0 => &name[..dot],
        _ => name,
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// Moves `from` to `to` below `root`, creating folders. Never replaces a
/// file. A change of case alone goes through a temporary name, so a
/// case-insensitive disk accepts it.
pub fn move_file(root: &Path, from: &str, to: &str) -> io::Result<()> {
    let source = root.join(from);
    let target = root.join(to);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
        let real_root = fs::canonicalize(root)?;
        if !fs::canonicalize(parent)?.starts_with(&real_root) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the new path is outside the library",
            ));
        }
    }
    if key(from) == key(to) {
        let temporary = temporary_name(&source);
        fs::rename(&source, &temporary)?;
        if let Err(e) = fs::rename(&temporary, &target) {
            let _ = fs::rename(&temporary, &source);
            return Err(e);
        }
        return Ok(());
    }
    if fs::symlink_metadata(&target).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "the new path is taken",
        ));
    }
    rename_or_copy(&source, &target)
}

/// Moves `from` below `from_root` to `to` below `to_root` (another library,
/// perhaps on another disk), creating folders. Never replaces a file, and
/// refuses a new path whose real folder is outside `to_root`.
pub fn move_between(from_root: &Path, from: &str, to_root: &Path, to: &str) -> io::Result<()> {
    if from_root == to_root {
        return move_file(from_root, from, to);
    }
    let source = from_root.join(from);
    let target = to_root.join(to);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
        let real_root = fs::canonicalize(to_root)?;
        if !fs::canonicalize(parent)?.starts_with(&real_root) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the new path is outside the library",
            ));
        }
    }
    if fs::symlink_metadata(&target).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "the new path is taken",
        ));
    }
    rename_or_copy(&source, &target)
}

/// Renames `source` to `target`; across file systems it copies, then
/// deletes the source.
fn rename_or_copy(source: &Path, target: &Path) -> io::Result<()> {
    match fs::rename(source, target) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => copy_then_delete(source, target),
        other => other,
    }
}

/// Copies the file `source` to `target`, then deletes `source`. A failed copy
/// removes the partial `target`, so the file stays only where it was.
pub fn copy_then_delete(source: &Path, target: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(source)?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "only a plain file can be copied to another disk",
        ));
    }
    // A target that is already there is never touched, not even removed.
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)?;
    let copied = fs::File::open(source).and_then(|mut input| {
        io::copy(&mut input, &mut out)?;
        out.sync_all()
    });
    drop(out);
    if let Err(e) = copied {
        let _ = fs::remove_file(target);
        return Err(e);
    }
    if let Ok(modified) = meta.modified() {
        let _ = fs::File::options()
            .write(true)
            .open(target)
            .and_then(|f| f.set_modified(modified));
    }
    if let Err(e) = fs::remove_file(source) {
        let _ = fs::remove_file(target);
        return Err(e);
    }
    Ok(())
}

fn temporary_name(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".moss-rename~");
    path.with_file_name(name)
}

/// Removes `rel`'s folder and the folders above it, while each is empty and
/// below `root`. Returns how many were removed.
pub fn prune_empty(root: &Path, rel: &str) -> usize {
    let mut removed = 0;
    let mut dir = split(rel).0.to_string();
    while !dir.is_empty() {
        if fs::remove_dir(root.join(&dir)).is_err() {
            break;
        }
        removed += 1;
        dir = split(&dir).0.to_string();
    }
    removed
}
