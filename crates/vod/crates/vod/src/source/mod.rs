//! Package source defines how vod reads media: a Source opens an item by ID
//! and returns a File. The engine never touches the filesystem directly.
//!
//! The types here are re-exported by the root crate, so a media server
//! implements `vod::Source` and `vod::File` without reaching into internals.
//! See docs/api.md §1.

use std::path::PathBuf;
use std::sync::RwLock;

use crate::context::Context;
use crate::error::{Error, Result, EOF, ERR_CLOSED};
use crate::gofmt::quote;
use crate::gotime::Time;

pub mod httpfile;
pub mod sourcetest;

sentinel!(
    /// ErrNotFound is returned (wrapped is fine; callers use `is`) by
    /// `Source::open` for an unknown or unreadable ID.
    pub ERR_NOT_FOUND, "vod: not found"
);

sentinel!(
    /// ErrChanged is returned (wrapped is fine; callers use `is`) when a File
    /// detects that the object changed while it was being read: a remote ETag no
    /// longer matches, or the size moved. The engine drops that ID from its cache
    /// and answers 503, never a truncated or mixed body; the next request reparses.
    pub ERR_CHANGED, "vod: source changed while reading"
);

/// Source opens media items by ID. The ID is opaque to vod.
pub trait Source: Send + Sync {
    /// Returns ERR_NOT_FOUND (`is`) for an unknown ID.
    fn open(&self, ctx: &Context, id: &str) -> Result<Box<dyn File>>;
}

/// File is one opened media item. Implementations must be safe for concurrent
/// `read_at`, and `read_at` must return an error on a short read (io.ReaderAt
/// contract: n < buf.len() implies an error; EOF at end of file is the
/// expected form). vod never serves a truncated segment.
///
/// `read_at` returns Go's `(n, err)` pair: bytes can be delivered together with
/// an error (`n == buf.len()` with EOF at the end of the file, or a short read).
pub trait File: Send + Sync {
    fn read_at(&self, buf: &mut [u8], off: i64) -> (usize, Option<Error>);
    fn close(&self) -> Result<()>;
    fn size(&self) -> i64;
    fn mod_time(&self) -> Time;
    /// Version identifies this exact content (ETag, or size+mtime+inode).
    /// Equal Version => identical bytes. It keys the metadata cache.
    fn version(&self) -> String;

    /// Go's `f.(*file)` type assertion: an implementation that wants to be
    /// recognised by package-level helpers (httpfile::stats_of) returns itself.
    /// Wrappers keep the default, so they are never mistaken for the original.
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        None
    }
}

/// `f.ReadAt` for callers that need all of `buf` or an error (`io.ReadFull`
/// over a ReaderAt, as the parsers do): a short read is an error even when the
/// implementation returned none.
pub fn read_full_at(f: &dyn File, buf: &mut [u8], off: i64) -> Result<()> {
    let (n, err) = f.read_at(buf, off);
    if n == buf.len() {
        return Ok(());
    }
    Err(err.unwrap_or_else(|| crate::error::ERR_UNEXPECTED_EOF.clone()))
}

/// DirSource serves files directly under Root. The ID is a plain file name:
/// empty, ".", "..", path separators, NUL and anything that escapes Root are
/// rejected. Only regular files are served.
#[derive(Clone, Debug, Default)]
pub struct DirSource {
    pub root: String,
}

impl DirSource {
    pub fn new(root: impl Into<String>) -> DirSource {
        DirSource { root: root.into() }
    }
}

impl Source for DirSource {
    /// Every failure to produce an open regular file is reported as
    /// ERR_NOT_FOUND, so callers never see filesystem error details.
    fn open(&self, _ctx: &Context, id: &str) -> Result<Box<dyn File>> {
        let not_found = |detail: String| Error::wrap(format!("{}: {}", *ERR_NOT_FOUND, detail), &ERR_NOT_FOUND);
        if !valid_id(id) {
            return Err(not_found(format!("bad id {}", quote(id))));
        }
        // Go also checks that filepath.Rel(Root, Join(Root, id)) does not
        // escape Root. valid_id leaves a single clean path element, so the
        // joined path is always directly under Root and the check cannot fire.
        let path = PathBuf::from(&self.root).join(id);
        let f = match std::fs::File::open(&path) {
            Ok(f) => f,
            Err(_) => return Err(not_found(quote(id))),
        };
        let fi = match f.metadata() {
            Ok(fi) => fi,
            Err(_) => return Err(not_found(quote(id))),
        };
        if !fi.file_type().is_file() {
            return Err(not_found(quote(id)));
        }
        let mod_time = Time::from(fi.modified().map_err(|_| not_found(quote(id)))?);
        Ok(Box::new(DirFile {
            path: path.to_string_lossy().into_owned(),
            file: RwLock::new(Some(f)),
            size: fi.len() as i64,
            mod_time,
            version: file_version(&fi),
        }))
    }
}

/// valid_id keeps an ID to one file name on every platform. Backslashes are
/// rejected even on unix so a Windows deployment cannot turn an ID into a path.
fn valid_id(id: &str) -> bool {
    if id.is_empty() || id == "." || id == ".." {
        return false;
    }
    if id.contains('\0') {
        return false;
    }
    if id.contains(['/', '\\']) {
        return false;
    }
    // filepath.IsAbs, VolumeName and Clean(id) == id: with no separator left
    // in id, none of them can reject what the checks above let through.
    true
}

/// DirFile is an open file plus the metadata captured at open time. Size and
/// ModTime stay those of the opened file even if the path is later replaced.
struct DirFile {
    path: String,
    file: RwLock<Option<std::fs::File>>,
    size: i64,
    mod_time: Time,
    version: String,
}

impl File for DirFile {
    /// `(*os.File).ReadAt`: loops until `buf` is full; EOF when the file ends
    /// first.
    fn read_at(&self, buf: &mut [u8], off: i64) -> (usize, Option<Error>) {
        let guard = self.file.read().unwrap();
        let Some(f) = guard.as_ref() else {
            return (0, Some(self.closed_err("read")));
        };
        if off < 0 {
            return (
                0,
                Some(Error::new(format!("readat {}: negative offset", self.path))),
            );
        }
        let mut n = 0usize;
        let mut off = off as u64;
        while n < buf.len() {
            match read_at_raw(f, &mut buf[n..], off) {
                Ok(0) => return (n, Some(EOF.clone())),
                Ok(m) => {
                    n += m;
                    off += m as u64;
                }
                Err(e) => {
                    return (
                        n,
                        Some(Error::wrap(format!("read {}: {}", self.path, e), &Error::from_io(&e))),
                    )
                }
            }
        }
        (n, None)
    }

    fn close(&self) -> Result<()> {
        match self.file.write().unwrap().take() {
            Some(_) => Ok(()),
            None => Err(self.closed_err("close")),
        }
    }

    fn size(&self) -> i64 {
        self.size
    }

    fn mod_time(&self) -> Time {
        self.mod_time
    }

    fn version(&self) -> String {
        self.version.clone()
    }
}

impl DirFile {
    fn closed_err(&self, op: &str) -> Error {
        Error::wrap(format!("{op} {}: file already closed", self.path), &ERR_CLOSED)
    }
}

#[cfg(unix)]
fn read_at_raw(f: &std::fs::File, buf: &mut [u8], off: u64) -> std::io::Result<usize> {
    use std::os::unix::fs::FileExt;
    loop {
        match f.read_at(buf, off) {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            r => return r,
        }
    }
}

#[cfg(not(unix))]
fn read_at_raw(f: &std::fs::File, buf: &mut [u8], off: u64) -> std::io::Result<usize> {
    use std::os::windows::fs::FileExt;
    f.seek_read(buf, off)
}

/// fileVersion identifies content by size, modification time and inode. The
/// inode catches a replaced file whose size and mtime happen to match.
#[cfg(unix)]
fn file_version(fi: &std::fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    let nanos = fi.mtime().wrapping_mul(1_000_000_000).wrapping_add(fi.mtime_nsec());
    format!("{}-{}-{}", fi.len() as i64, nanos, fi.ino())
}

/// fileVersion identifies content by size and modification time; this platform
/// exposes no portable inode number.
#[cfg(not(unix))]
fn file_version(fi: &std::fs::Metadata) -> String {
    let t = Time::from(fi.modified().unwrap());
    format!("{}-{}", fi.len() as i64, t.unix_nano())
}

#[cfg(test)]
mod dirsource_tests;
#[cfg(test)]
mod sourcetest_tests;
