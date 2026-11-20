//! Reads one directory for the folder browser. Port of
//! `internal/admin/fs/service.go`.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::platform::api::{self, Failure};

/// The default cap on the entries of one listing.
pub const MAX_ENTRIES: usize = 1000;

/// One subdirectory of a listed directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The name inside the listed directory.
    pub name: String,
    /// Absolute and symlink-resolved: the value a client sends back as
    /// `root_path`.
    pub path: String,
}

/// The directory a request asked for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    /// Cleaned and symlink-resolved.
    pub path: String,
    /// The parent, `None` at `/`.
    pub parent: Option<String>,
    /// The subdirectories, sorted by name.
    pub entries: Vec<Entry>,
    /// Whether a listable entry exists beyond the cap. The listing is one
    /// snapshot, and the total is not counted.
    pub truncated: bool,
}

/// Reads directories with an entry cap, so a test can use a small one.
#[derive(Debug, Clone, Copy)]
pub struct Service {
    limit: usize,
}

impl Service {
    /// A service that lists at most `limit` entries.
    pub fn new(limit: usize) -> Service {
        Service { limit }
    }

    /// Answers the directory at `p`. `p` must be absolute and free of NUL
    /// bytes. Symlinks and `..` are resolved before anything is read, so the
    /// answer always names the directory moss would scan.
    pub fn list(&self, p: &str) -> Result<Listing, Failure> {
        if p.contains('\0') {
            return Err(Failure::Api(
                api::Invalid::new("path", api::Expected::AbsolutePath, api::Got::Invalid)
                    .error(api::ErrorCode::InvalidPath, "path contains a NUL byte"),
            ));
        }
        if !Path::new(p).is_absolute() {
            let got = if p.is_empty() {
                api::Got::Missing
            } else {
                api::Got::Invalid
            };
            return Err(Failure::Api(
                api::Invalid::new("path", api::Expected::AbsolutePath, got)
                    .error(api::ErrorCode::InvalidPath, "path must be absolute"),
            ));
        }
        // Not cleaned first: a lexical `..` after a symlink would name the
        // wrong directory. `canonicalize` resolves `..` against the real
        // parent.
        let resolved = std::fs::canonicalize(p).map_err(|e| path_error(p, e))?;
        let meta = std::fs::metadata(&resolved).map_err(|e| path_error(p, e))?;
        let resolved = resolved.to_string_lossy().into_owned();
        if !meta.is_dir() {
            return Err(Failure::Api(not_a_directory(format!(
                "{resolved} is not a directory"
            ))));
        }
        let mut dirents: Vec<(String, PathBuf)> = Vec::new();
        let read = std::fs::read_dir(&resolved).map_err(|e| path_error(p, e))?;
        for entry in read {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => return Err(path_error(p, e)),
            };
            dirents.push((
                entry.file_name().to_string_lossy().into_owned(),
                entry.path(),
            ));
        }
        // Go's `os.ReadDir` returns names sorted by bytes; `std::fs::read_dir`
        // does not, so sort before applying the cap.
        dirents.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));

        let mut listing = Listing {
            parent: parent_of(&resolved),
            path: resolved.clone(),
            entries: Vec::new(),
            truncated: false,
        };
        for (name, full) in dirents {
            let Some(entry) = entry_of(&resolved, &name, &full) else {
                continue;
            };
            if listing.entries.len() == self.limit {
                listing.truncated = true;
                break;
            }
            listing.entries.push(entry);
        }
        Ok(listing)
    }
}

/// Whether `d` is a directory, or a symlink that resolves to one, and its
/// entry. Broken links and links to files are skipped.
fn entry_of(dir: &str, name: &str, full: &Path) -> Option<Entry> {
    let meta = std::fs::symlink_metadata(full).ok()?;
    if meta.file_type().is_symlink() {
        let target = std::fs::canonicalize(full).ok()?;
        let target_meta = std::fs::metadata(&target).ok()?;
        if !target_meta.is_dir() {
            return None;
        }
        return Some(Entry {
            name: name.to_string(),
            path: target.to_string_lossy().into_owned(),
        });
    }
    if !meta.is_dir() {
        return None;
    }
    Some(Entry {
        name: name.to_string(),
        path: Path::new(dir).join(name).to_string_lossy().into_owned(),
    })
}

/// The parent of a resolved path, or `None` at `/`.
pub fn parent_of(resolved: &str) -> Option<String> {
    let path = Path::new(resolved);
    match path.parent() {
        Some(parent) if parent != path => Some(parent.to_string_lossy().into_owned()),
        _ => None,
    }
}

/// A 400 `not_a_directory` for the `path` query value.
fn not_a_directory(message: String) -> api::Error {
    api::Invalid::new("path", api::Expected::Directory, api::Got::Invalid)
        .error(api::ErrorCode::NotADirectory, message)
}

/// Maps a filesystem error on `p` to the API error for it. Anything else is
/// internal: the detail goes to the log, not the client.
pub(crate) fn path_error(p: &str, error: std::io::Error) -> Failure {
    match error.kind() {
        ErrorKind::NotFound => Failure::Api(api::error(
            api::ErrorCode::PathNotFound,
            format!("no such directory: {p}"),
        )),
        ErrorKind::PermissionDenied => Failure::Api(api::error(
            api::ErrorCode::PermissionDenied,
            format!("permission denied: {p}"),
        )),
        ErrorKind::NotADirectory => {
            Failure::Api(not_a_directory(format!("{p} is not a directory")))
        }
        _ => Failure::internal(super::super::settings::Error::new(format!(
            "fs: list {p}: {error}"
        ))),
    }
}
