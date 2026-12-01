//! Serves media files from the local filesystem as a vod `Source`. Port of
//! `internal/storage/local`.
//!
//! moss stores the root and the relative path of every video file; the locator
//! maps a vod id (a `video_files` id) to that pair, and this module opens the
//! file, refusing anything that would leave the library root.

mod locator;
mod version;

pub use locator::{DbLocator, LocatorError, POOL_SIZE};

#[cfg(test)]
pub(crate) mod stream_tests;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use vod::context::Context;
use vod::gotime::Time;
use vod::source::Id;

use crate::vodengine::{Error, Result, ERR_NOT_FOUND};

/// Maps a vod id to where its file lives. Implementations return an error
/// matching [`ERR_NOT_FOUND`] for an unknown id.
///
/// The lookup is synchronous: vod's `Source::open` runs on a blocking thread
/// and cannot await a query. The playback step's implementation reads the
/// catalog through the vod index connection (handoff O5), which is a
/// synchronous handle on the same database.
pub trait Locator: Send + Sync {
    /// The library root and the file's path relative to it.
    fn locate(&self, id: &str) -> Result<(String, String)>;
}

/// A locator over a fixed table, for tests and for a cold cache.
#[derive(Debug, Default)]
pub struct Fixed {
    entries: std::collections::BTreeMap<String, (String, String)>,
}

impl Fixed {
    /// Builds a locator from `(id, root, relative path)` rows.
    pub fn new(rows: impl IntoIterator<Item = (String, String, String)>) -> Fixed {
        Fixed {
            entries: rows
                .into_iter()
                .map(|(id, root, rel)| (id, (root, rel)))
                .collect(),
        }
    }
}

impl Locator for Fixed {
    fn locate(&self, id: &str) -> Result<(String, String)> {
        self.entries
            .get(id)
            .cloned()
            .ok_or_else(|| ERR_NOT_FOUND.clone())
    }
}

/// [`Locator`] over `os.File`'s own `Source`.
#[derive(Clone)]
pub struct Source {
    locator: Arc<dyn Locator>,
    /// Opens on-demand files; `None` uses the process's opener.
    opener: Option<Arc<dyn super::stream::Opener>>,
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("local::Source").finish_non_exhaustive()
    }
}

/// A source over `locator`, as Go's `local.New`.
pub fn new(locator: Arc<dyn Locator>) -> Source {
    Source {
        locator,
        opener: None,
    }
}

impl Source {
    /// Opens on-demand files with `opener` instead of the process's one.
    pub fn with_opener(mut self, opener: Arc<dyn super::stream::Opener>) -> Source {
        self.opener = Some(opener);
        self
    }
}

impl vod::source::Source for Source {
    /// The file for `id`. Paths that would leave the library root, and
    /// anything that is not a regular file, are reported as `ERR_NOT_FOUND`.
    /// Symlinks are followed on purpose: libraries are often linked in.
    fn open(&self, _ctx: &Context, id: &Id) -> Result<Box<dyn vod::source::File>> {
        let id = id.as_str().unwrap_or_default().to_string();
        let (root, rel) = self.locator.locate(&id)?;
        open_located(id, &root, &rel, self.opener.clone())
    }
}

/// Opens the file `rel` under `root` the way [`Source`] opens a located id:
/// the same root check, and a marker opens as its on-demand stream. `opener`
/// `None` uses the process's opener. For a caller that has already looked the
/// file up (the original-file download).
pub fn open_file(
    id: &str,
    root: &str,
    rel: &str,
    opener: Option<Arc<dyn super::stream::Opener>>,
) -> Result<Box<dyn vod::source::File>> {
    open_located(id.to_string(), root, rel, opener)
}

/// The body of [`Source::open`] once the id is located.
fn open_located(
    id: String,
    root: &str,
    rel: &str,
    opener: Option<Arc<dyn super::stream::Opener>>,
) -> Result<Box<dyn vod::source::File>> {
    if !is_local(rel) {
        return Err(not_found(format!("local: unsafe path for {id:?}")));
    }

    let path = std::path::Path::new(root).join(rel);
    let file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(not_found(format!("local: open {id:?}")));
        }
        Err(e) => {
            return Err(Error::wrap(
                format!("local: open {id:?}: {}", e.kind_message()),
                &Error::from_io(&e),
            ));
        }
    };
    let meta = match file.metadata() {
        Ok(meta) => meta,
        Err(e) => {
            return Err(Error::wrap(
                format!("local: stat {id:?}: {}", e.kind_message()),
                &Error::from_io(&e),
            ));
        }
    };
    if !meta.is_file() {
        return Err(not_found(format!("local: {id:?} is not a regular file")));
    }
    if super::stream::is_marker(rel) {
        return open_marker(&path, &meta, id, opener);
    }
    let version = version::version(&meta);
    Ok(Box::new(File {
        file,
        size: meta.len() as i64,
        mod_time: mtime(&meta),
        version,
        closed: AtomicBool::new(false),
        id,
    }))
}

/// What a download of the file `rel` under `root` is: the name to save it
/// under and its size in bytes. A marker reports its stream's name and size
/// (see [`super::stream::original_name`]). An unsafe path, a missing file and
/// anything that is not a regular file are `NotFound`.
pub fn describe_file(root: &str, rel: &str) -> std::io::Result<(String, u64)> {
    let not_found = || std::io::Error::from(std::io::ErrorKind::NotFound);
    if !is_local(rel) {
        return Err(not_found());
    }
    let path = std::path::Path::new(root).join(rel);
    let meta = std::fs::metadata(&path)?;
    if !meta.is_file() {
        return Err(not_found());
    }
    Ok((
        super::stream::original_name(&path),
        super::stream::recorded_size(&path, &meta),
    ))
}

/// The path of the file `rel` under `root`, or `None` when `rel` is not a
/// safe path below the root (the same rule [`Source`] opens by).
pub fn file_path(root: &str, rel: &str) -> Option<std::path::PathBuf> {
    is_local(rel).then(|| std::path::Path::new(root).join(rel))
}

/// `fmt.Errorf("...: %w", vodengine.ErrNotFound)`.
fn not_found(message: String) -> Error {
    Error::wrap(
        format!("{message}: {}", ERR_NOT_FOUND.message()),
        &ERR_NOT_FOUND,
    )
}

/// Opens an on-demand file: reads the marker and asks the engine for a
/// reader (see [`super::stream`]).
fn open_marker(
    path: &std::path::Path,
    meta: &std::fs::Metadata,
    id: String,
    opener: Option<Arc<dyn super::stream::Opener>>,
) -> Result<Box<dyn vod::source::File>> {
    let fail = |message: String| Error::new_bytes(format!("stream {id:?}: {message}"));
    let text = std::fs::read_to_string(path).map_err(|e| fail(e.to_string()))?;
    let marker: super::stream::Marker =
        serde_json::from_str(&text).map_err(|e| fail(format!("bad marker: {e}")))?;
    // An unavailable source carries its reason (`Error::downcast_ref`), so
    // the probe and the playback start can answer with it.
    let unavailable =
        |u: super::stream::Unavailable| Error::value(format!("stream {id:?}: {}", u.message()), u);
    let opener = opener
        .or_else(super::stream::opener)
        .ok_or_else(|| unavailable(super::stream::Unavailable::EngineStopped))?;
    let (stream, runtime) = opener.open(&marker).map_err(|e| match e {
        super::stream::OpenError::Unavailable(u) => unavailable(u),
        super::stream::OpenError::Failed(message) => fail(message),
    })?;
    let size = marker.size();
    let reopen_marker = marker.clone();
    let reopen: super::stream::Reopen = Arc::new(move || {
        opener
            .open(&reopen_marker)
            .map(|(stream, _)| stream)
            .map_err(|e| e.to_string())
    });
    Ok(Box::new(StreamedFile {
        reader: super::stream::BlockingReader::new(stream, runtime, size)
            .with_pool(reopen, super::stream::POOL_STREAMS),
        mod_time: mtime(meta),
        version: marker.version(),
        closed: AtomicBool::new(false),
        id,
    }))
}

/// An on-demand file: bytes come from a download engine as they are read.
///
/// vod keeps one open file per asset and every request reads through it, so
/// the reader keeps a small pool of engine streams (one per place being read)
/// and stops a read when vod's read context for the calling thread is
/// cancelled (or, outside vod, the thread's
/// [`read_cancel`](super::stream::read_cancel)).
pub struct StreamedFile {
    reader: super::stream::BlockingReader,
    mod_time: Time,
    version: String,
    closed: AtomicBool,
    id: String,
}

impl vod::source::File for StreamedFile {
    /// As [`File::read_at`]: a short read reports EOF; a stalled download
    /// reports an error after the read timeout.
    fn read_at(&self, buf: &mut [u8], off: i64) -> (usize, Option<Error>) {
        self.read_at_access(buf, off, vod::source::Access::Sequential)
    }

    /// A small read is bounded to its bytes, so the download reads nothing
    /// ahead of it ([`BlockingReader::read_small`](super::stream::BlockingReader::read_small)).
    fn read_at_access(
        &self,
        buf: &mut [u8],
        off: i64,
        access: vod::source::Access,
    ) -> (usize, Option<Error>) {
        if self.closed.load(Ordering::SeqCst) {
            return (
                0,
                Some(Error::wrap(
                    format!("read {}: file already closed", self.id),
                    &vod::error::ERR_CLOSED,
                )),
            );
        }
        if off < 0 {
            return (
                0,
                Some(Error::new_bytes(format!(
                    "read {}: invalid offset",
                    self.id
                ))),
            );
        }
        let mut read = || match access {
            vod::source::Access::Small => self.reader.read_small(buf, off as u64),
            vod::source::Access::Sequential => self.reader.read_at(buf, off as u64),
        };
        // vod names the work this read serves: a request, a probe, or a load
        // shared by several requests, which ends only when none still waits.
        // Outside vod (the original-file download) the caller's
        // `with_read_cancel` stays in force.
        let read = match vod::source::read_context() {
            Some(ctx) => super::stream::with_read_cancel(ctx.cancel_token(), read),
            None => read(),
        };
        match read {
            Ok(n) if n == buf.len() => (n, None),
            Ok(n) => (
                n,
                Some(Error::wrap(
                    format!("read {}: unexpected EOF", self.id),
                    &vod::error::EOF,
                )),
            ),
            Err(e) => (
                0,
                Some(Error::wrap(
                    format!("read {}: {}", self.id, e),
                    &Error::from_io(&e),
                )),
            ),
        }
    }

    fn close(&self) -> Result<()> {
        if self.closed.swap(true, Ordering::SeqCst) {
            return Err(Error::wrap(
                format!("close {}: file already closed", self.id),
                &vod::error::ERR_CLOSED,
            ));
        }
        self.reader.close();
        Ok(())
    }

    fn size(&self) -> i64 {
        self.reader.size() as i64
    }

    fn mod_time(&self) -> Time {
        self.mod_time
    }

    fn version(&self) -> String {
        self.version.clone()
    }
}

/// One opened media item.
pub struct File {
    file: std::fs::File,
    size: i64,
    mod_time: Time,
    version: String,
    closed: AtomicBool,
    id: String,
}

impl std::fmt::Debug for File {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("local::File")
            .field("id", &self.id)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl vod::source::File for File {
    /// Go's `os.File.ReadAt`: a short read always reports an error, and EOF at
    /// the end of the file is the expected form.
    fn read_at(&self, buf: &mut [u8], off: i64) -> (usize, Option<Error>) {
        if self.closed.load(Ordering::SeqCst) {
            return (
                0,
                Some(Error::wrap(
                    format!("read {}: file already closed", self.id),
                    &vod::error::ERR_CLOSED,
                )),
            );
        }
        if off < 0 {
            return (
                0,
                Some(Error::new_bytes(format!(
                    "read {}: invalid offset",
                    self.id
                ))),
            );
        }
        match read_at(&self.file, buf, off as u64) {
            Ok(n) if n == buf.len() => (n, None),
            Ok(n) => (
                n,
                Some(Error::wrap(
                    format!("read {}: unexpected EOF", self.id),
                    &vod::error::EOF,
                )),
            ),
            Err(e) => (
                0,
                Some(Error::wrap(
                    format!("read {}: {}", self.id, e.kind_message()),
                    &Error::from_io(&e),
                )),
            ),
        }
    }

    fn close(&self) -> Result<()> {
        if self.closed.swap(true, Ordering::SeqCst) {
            return Err(Error::wrap(
                format!("close {}: file already closed", self.id),
                &vod::error::ERR_CLOSED,
            ));
        }
        Ok(())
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

/// `filepath.IsLocal`: a non-empty path that is not absolute and does not
/// climb out of its root.
fn is_local(rel: &str) -> bool {
    if rel.is_empty() || rel.starts_with('/') {
        return false;
    }
    // filepath.IsLocal on Unix also refuses a path that is only separators and
    // any element equal to "..".
    let mut any = false;
    for part in rel.split('/') {
        match part {
            "" | "." => {}
            ".." => return false,
            _ => any = true,
        }
    }
    any
}

/// The file's modification time as vod's `Time`.
fn mtime(meta: &std::fs::Metadata) -> Time {
    let Ok(modified) = meta.modified() else {
        return Time::zero();
    };
    let nanos = match modified.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i64,
        Err(e) => -(e.duration().as_nanos() as i64),
    };
    Time::from_unix_nano(nanos)
}

/// The `File::Version` a file with `meta` would report; scanners use it to
/// detect changes without opening the file.
pub(crate) fn version_of(meta: &std::fs::Metadata) -> String {
    version::version(meta)
}

#[cfg(unix)]
fn read_at(file: &std::fs::File, buf: &mut [u8], off: u64) -> std::io::Result<usize> {
    use std::os::unix::fs::FileExt as _;
    file.read_at(buf, off)
}

#[cfg(not(unix))]
fn read_at(file: &std::fs::File, buf: &mut [u8], off: u64) -> std::io::Result<usize> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let mut file = file;
    file.seek(SeekFrom::Start(off))?;
    file.read(buf)
}

/// `os.IsNotExist` message text for a wrapped I/O error, without Go's
/// `*PathError` prefix.
trait KindMessage {
    fn kind_message(&self) -> String;
}

impl KindMessage for std::io::Error {
    fn kind_message(&self) -> String {
        self.to_string()
    }
}
